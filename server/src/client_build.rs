//! version.json is published last, atomically switching which clients can play.
use crate::Error;
use axum::{
    extract::{Request, State},
    http::{HeaderMap, HeaderValue, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use std::{
    env, fs,
    io::ErrorKind,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

const BUILD: &str = "x-warzone-build";

#[derive(Deserialize)]
struct Manifest {
    balance: String,
    contract: String,
    scene: String,
    build: String,
    #[serde(default)]
    compatible: Vec<String>,
}

impl Manifest {
    fn accepts(&self, headers: &HeaderMap) -> bool {
        let mut builds = headers.get_all(BUILD).iter();
        let Some(client) = builds.next() else {
            return false;
        };
        builds.next().is_none()
            && (client == self.build.as_str()
                || self.compatible.iter().any(|id| client == id.as_str()))
    }
}

pub struct ManifestFile {
    path: PathBuf,
    scene: String,
    test: bool,
    api_only: AtomicBool,
}

impl ManifestFile {
    pub fn configured(test: bool, scene: &str) -> Arc<Self> {
        let configured = env::var_os("WARZONE_WEB_VERSION");
        let api_only = test && configured.is_none();
        let path = configured.map(PathBuf::from).unwrap_or_else(|| {
            let local = PathBuf::from("web/dist/version.json");
            if !test
                && matches!(local.try_exists(), Ok(false))
                && let Ok(exe) = env::current_exe()
            {
                return exe.with_file_name("version.json");
            }
            local
        });
        println!("Web build manifest: {}", path.display());
        Arc::new(Self {
            api_only: AtomicBool::new(api_only && matches!(path.try_exists(), Ok(false))),
            path,
            scene: scene.to_owned(),
            test,
        })
    }

    fn load(&self) -> anyhow::Result<Option<Manifest>> {
        // A standalone test API can run before the first local web build.
        // Once published, a lost or malformed file must never open the gate.
        let bytes = match fs::read(&self.path) {
            Err(e) if e.kind() == ErrorKind::NotFound && self.api_only.load(Ordering::Acquire) => {
                return Ok(None);
            }
            other => other?,
        };
        self.api_only.store(false, Ordering::Release);
        let manifest: Manifest = serde_json::from_slice(&bytes)?;
        let valid = |id: &String| {
            id.len() == 20 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        };
        anyhow::ensure!(
            valid(&manifest.build) && manifest.compatible.iter().all(valid),
            "Invalid web build identifier"
        );
        anyhow::ensure!(
            manifest.balance == warzone_shared::tuning::BALANCE_HASH,
            "Web and server balance differ"
        );
        anyhow::ensure!(
            manifest.contract == warzone_shared::tuning::CONTRACT_HASH,
            "Web and server gameplay contracts differ"
        );
        anyhow::ensure!(manifest.scene == self.scene, "Web and server scenes differ");
        Ok(Some(manifest))
    }
}

pub async fn enforce(
    State(source): State<Arc<ManifestFile>>,
    req: Request,
    next: Next,
) -> Response {
    let test = source.test;
    let release = tokio::task::spawn_blocking(move || source.load()).await;
    let mut response = match release {
        Ok(Ok(Some(manifest))) => {
            let mut response = if manifest.accepts(req.headers()) {
                next.run(req).await
            } else {
                Error(
                    StatusCode::UPGRADE_REQUIRED,
                    api_text!(ru, system.update).into(),
                )
                .into_response()
            };
            response
                .headers_mut()
                .insert(BUILD, HeaderValue::from_str(&manifest.build).unwrap());
            response
        }
        Ok(Ok(None)) => next.run(req).await,
        _ => Error(
            StatusCode::SERVICE_UNAVAILABLE,
            api_text!(ru, system.version_error).into(),
        )
        .into_response(),
    };
    if test {
        response
            .headers_mut()
            .insert("x-warzone-test", HeaderValue::from_static("1"));
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Json, body::Body, handler::Handler, middleware::from_fn_with_state};
    use serde_json::json;

    const OLD: &str = "0123456789abcdef0123";
    const NEW: &str = "aaaa0000111122223333";

    const SCENE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    fn manifest(build: &str, compatible: &[&str]) -> serde_json::Value {
        json!({
            "balance": warzone_shared::tuning::BALANCE_HASH,
            "contract": warzone_shared::tuning::CONTRACT_HASH,
            "scene": SCENE, "build": build, "compatible": compatible,
        })
    }

    fn source(test: bool, api_only: bool) -> Arc<ManifestFile> {
        Arc::new(ManifestFile {
            path: env::temp_dir().join(format!(
                "warzone-client-build-{}.json",
                crate::random_hex(16).unwrap()
            )),
            test,
            scene: SCENE.to_owned(),
            api_only: AtomicBool::new(api_only),
        })
    }

    fn request(source: &Arc<ManifestFile>, builds: &[&str], body: &'static str) -> Response {
        async fn action(Json(()): Json<()>) -> StatusCode {
            StatusCode::NO_CONTENT
        }
        let mut req = Request::post("/profile/action").header("content-type", "application/json");
        for id in builds {
            req = req.header(BUILD, *id);
        }
        let handler = action.layer(from_fn_with_state(source.clone(), enforce));
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(handler.call(req.body(Body::from(body)).unwrap(), ()))
    }

    #[test]
    fn mandatory_release_rejects_old_missing_and_ambiguous_clients_before_json_extraction() {
        let file = source(false, false);
        fs::write(&file.path, manifest(NEW, &[]).to_string()).unwrap();
        for headers in [&[][..], &[OLD], &[NEW, OLD], &["bad"]] {
            let response = request(&file, headers, "malformed");
            assert_eq!(response.status(), StatusCode::UPGRADE_REQUIRED);
            assert_eq!(response.headers()[BUILD], NEW);
            assert_eq!(response.headers()["content-type"], "application/json");
            assert!(!response.headers().contains_key("x-warzone-test"));
        }
        assert_eq!(
            request(&file, &[NEW], "malformed").status(),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            request(&file, &[NEW], "null").status(),
            StatusCode::NO_CONTENT
        );
        fs::remove_file(&file.path).unwrap();
    }

    #[test]
    fn soft_release_only_keeps_explicit_clients_until_the_next_required_release() {
        let file = source(true, true);
        assert_eq!(request(&file, &[], "null").status(), StatusCode::NO_CONTENT);
        fs::write(&file.path, manifest(NEW, &[OLD]).to_string()).unwrap();
        for id in [NEW, OLD] {
            let response = request(&file, &[id], "null");
            assert_eq!(response.status(), StatusCode::NO_CONTENT);
            assert_eq!(response.headers()[BUILD], NEW);
            assert_eq!(response.headers()["x-warzone-test"], "1");
        }
        let unknown = request(&file, &["cccccccccccccccccccc"], "null");
        assert_eq!(unknown.status(), StatusCode::UPGRADE_REQUIRED);
        assert_eq!(unknown.headers()["x-warzone-test"], "1");
        fs::write(&file.path, manifest(NEW, &[]).to_string()).unwrap();
        assert_eq!(
            request(&file, &[OLD], "null").status(),
            StatusCode::UPGRADE_REQUIRED
        );
        fs::remove_file(&file.path).unwrap();
        assert_eq!(
            request(&file, &[NEW], "null").status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
    }

    #[test]
    fn matching_build_cannot_override_a_mismatched_or_missing_gameplay_identity() {
        let file = source(false, false);
        for key in ["balance", "contract", "scene"] {
            let mut release = manifest(NEW, &[OLD]);
            release[key] = json!("f".repeat(64));
            for missing in [false, true] {
                if missing {
                    release.as_object_mut().unwrap().remove(key);
                }
                fs::write(&file.path, release.to_string()).unwrap();
                for id in [NEW, OLD] {
                    assert_eq!(
                        request(&file, &[id], "null").status(),
                        StatusCode::SERVICE_UNAVAILABLE
                    );
                }
            }
        }
        fs::remove_file(&file.path).unwrap();
    }

    #[test]
    fn invalid_or_missing_manifest_blocks_play_and_recovers_without_restart() {
        let file = source(false, false);
        assert_eq!(
            request(&file, &[NEW], "null").status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
        for invalid in [
            "{".into(),
            json!({"build":NEW}).to_string(),
            json!({"balance":"0000","build":NEW}).to_string(),
            manifest("xyz", &[]).to_string(),
            manifest(NEW, &[&OLD.to_uppercase()]).to_string(),
        ] {
            fs::write(&file.path, invalid).unwrap();
            let response = request(&file, &[NEW], "null");
            assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
            assert!(!response.headers().contains_key(BUILD));
        }
        fs::write(&file.path, manifest(NEW, &[]).to_string()).unwrap();
        assert_eq!(
            request(&file, &[NEW], "null").status(),
            StatusCode::NO_CONTENT
        );
        fs::remove_file(&file.path).unwrap();
    }
}
