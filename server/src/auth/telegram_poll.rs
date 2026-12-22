use crate::{App, auth};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio::{sync::Mutex, task::JoinSet, time::Instant};

const RETRY_DELAY: Duration = Duration::from_secs(5);
const MAX_PENDING: usize = 32;

#[derive(Deserialize)]
struct PendingUpdate {
    update_id: i64,
    #[serde(flatten)]
    update: auth::BotUpdate,
}

#[derive(Deserialize)]
struct TelegramResult<T> {
    ok: bool,
    result: T,
}

#[derive(Clone)]
struct BotApi {
    agent: ureq::Agent,
    token: Arc<str>,
}

#[derive(Debug)]
enum Failure {
    Http(u16),
    RateLimited(Duration),
    Transport,
    InvalidResponse,
}

impl Failure {
    fn retry_after(&self) -> Duration {
        match self {
            Self::RateLimited(delay) => *delay,
            _ => RETRY_DELAY,
        }
    }
}

impl BotApi {
    async fn call<T: serde::de::DeserializeOwned + Send + 'static>(
        &self,
        method: &'static str,
        payload: Value,
    ) -> Result<T, Failure> {
        let api = self.clone();
        tokio::task::spawn_blocking(move || {
            let request = api.agent.post(&format!(
                "https://api.telegram.org/bot{}/{method}",
                api.token
            ));
            let response = if method == "sendPhoto" {
                request
                    .set("Content-Type", super::telegram_menu::MULTIPART)
                    .send_bytes(&super::telegram_menu::photo_body(&payload))
            } else {
                request.send_json(payload)
            }
            .map_err(|error| match error {
                ureq::Error::Status(429, response) => {
                    let delay = response
                        .into_json::<Value>()
                        .ok()
                        .and_then(|v| v["parameters"]["retry_after"].as_u64())
                        .unwrap_or(RETRY_DELAY.as_secs())
                        .clamp(1, 3600);
                    Failure::RateLimited(Duration::from_secs(delay))
                }
                ureq::Error::Status(code, _) => Failure::Http(code),
                ureq::Error::Transport(_) => Failure::Transport,
            })?;
            let result: TelegramResult<T> =
                response.into_json().map_err(|_| Failure::InvalidResponse)?;
            result
                .ok
                .then_some(result.result)
                .ok_or(Failure::InvalidResponse)
        })
        .await
        .map_err(|_| Failure::Transport)?
    }

    async fn send(&self, reply: auth::BotReply, cooldown: &Mutex<Instant>) {
        let expires = reply.expires.unwrap_or_else(|| crate::now() + 60);
        let mut reply = reply.body;
        let Some(method) = reply
            .as_object_mut()
            .and_then(|fields| fields.remove("method"))
        else {
            return;
        };
        let method = match method.as_str() {
            Some("sendMessage") => "sendMessage",
            Some("sendPhoto") => "sendPhoto",
            Some("editMessageText") => "editMessageText",
            Some("answerCallbackQuery") => "answerCallbackQuery",
            _ => return,
        };
        deliver(cooldown, expires, || {
            self.call::<Value>(method, reply.clone())
        })
        .await;
    }
}

// Keep the Bot API's retry_after across all long-poll replies. A transport
// retry releases the sender, so other chats need not wait for its backoff.
async fn deliver<F: Future<Output = Result<Value, Failure>>>(
    cooldown: &Mutex<Instant>,
    expires: i64,
    mut send: impl FnMut() -> F,
) {
    for attempt in 1..=3 {
        let mut resume = cooldown.lock().await;
        if *resume > Instant::now() {
            if resume.saturating_duration_since(Instant::now()).as_secs() as i64
                >= expires - crate::now()
            {
                return;
            }
            tokio::time::sleep_until(*resume).await;
        }
        if crate::now() >= expires {
            return;
        }
        let error = match send().await {
            Ok(_) => return,
            Err(Failure::Http(code @ 400..=499)) => {
                eprintln!("Telegram rejected bot reply with HTTP {code}");
                return;
            }
            Err(error) => error,
        };
        let wait = error.retry_after();
        if matches!(error, Failure::RateLimited(_)) {
            *resume = Instant::now() + wait;
        }
        drop(resume);
        if attempt == 3 || wait.as_secs() as i64 >= expires - crate::now() {
            eprintln!("Telegram long poll stopped retrying a reply");
            return;
        }
        tokio::time::sleep(wait).await;
    }
}

pub fn start(app: &App) {
    let token = app
        .telegram_token
        .as_deref()
        .expect("Telegram long poll token");
    let api = BotApi {
        agent: app.telegram_agent(Duration::from_secs(30)),
        token: Arc::from(token),
    };
    let app = app.clone();
    tokio::spawn(async move {
        // Telegram confirms these updates when it receives the next offset.
        let mut offset = 0;
        let mut replies = JoinSet::new();
        let cooldown = Arc::new(Mutex::new(Instant::now()));
        loop {
            let updates = api
                .call::<Vec<PendingUpdate>>(
                    "getUpdates",
                    json!({"offset":offset,"timeout":20,"limit":20,
                           "allowed_updates":["message","callback_query"]}),
                )
                .await;
            match updates {
                // A successful empty poll already acknowledged the old offset.
                // Telegram may choose a new random ID after a week of inactivity.
                Ok(updates) if updates.is_empty() => offset = 0,
                Ok(updates) => {
                    for item in updates {
                        if replies.len() >= MAX_PENDING
                            && let Some(Err(error)) = replies.join_next().await
                        {
                            eprintln!("Telegram reply worker failed: {error}");
                        }
                        match auth::handle_bot_update(app.clone(), item.update).await {
                            Ok(reply) => {
                                // The DB command has completed. Only its response
                                // may be retried, never the command itself.
                                let sender = api.clone();
                                let cooldown = cooldown.clone();
                                replies.spawn(async move { sender.send(reply, &cooldown).await });
                                offset = item.update_id + 1;
                            }
                            Err(_) => {
                                tokio::time::sleep(RETRY_DELAY).await;
                                break;
                            }
                        }
                    }
                }
                Err(error) => {
                    match error {
                        Failure::Http(409) => eprintln!(
                            "Telegram long poll HTTP 409: webhook or second poller is active"
                        ),
                        Failure::Http(code) => eprintln!("Telegram long poll HTTP {code}"),
                        _ => eprintln!("Telegram long poll could not fetch updates"),
                    }
                    tokio::time::sleep(error.retry_after()).await;
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, future::ready, pin::pin};

    #[test]
    fn telegram_retry_yields_to_another_reply_and_respects_code_expiry() {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
            .block_on(async {
                let cooldown = Mutex::new(Instant::now());
                let calls = Cell::new(0);
                let mut first = pin!(deliver(&cooldown, crate::now() + 60, || {
                    calls.set(calls.get() + 1);
                    ready(Err(Failure::Transport))
                }));
                // Leave the first reply pending in backoff.
                assert!(
                    tokio::time::timeout(Duration::from_millis(5), &mut first)
                        .await
                        .is_err()
                );
                let second = deliver(&cooldown, crate::now() + 60, || {
                    calls.set(calls.get() + 1);
                    ready(Ok(Value::Null))
                });
                tokio::time::timeout(Duration::from_secs(1), second)
                    .await
                    .unwrap();
                assert_eq!(calls.get(), 2);

                let expired = || -> std::future::Ready<Result<Value, Failure>> {
                    panic!("attempted to send an expired reply")
                };
                deliver(&cooldown, crate::now(), expired).await;
                let limited = deliver(&cooldown, crate::now() + 60, || {
                    calls.set(calls.get() + 1);
                    ready(Err(Failure::RateLimited(Duration::from_secs(3600))))
                });
                tokio::time::timeout(Duration::from_secs(1), limited)
                    .await
                    .unwrap();
                // The next code will expire before the shared cooldown ends.
                deliver(&cooldown, crate::now() + 120, expired).await;
                assert_eq!(calls.get(), 3);
            });
    }
}
