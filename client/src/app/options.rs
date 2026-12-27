//! Window dimensions accepted at startup. The browser canvas may start small
//! while an embedded view is opening or changing orientation.
pub(crate) fn window_size(size: &str, browser: bool) -> Result<(u32, u32), &'static str> {
    let (w, h) = size.split_once('x').ok_or("Use WIDTHxHEIGHT")?;
    let width = w.parse::<u32>().map_err(|_| "Invalid window width")?;
    let height = h.parse::<u32>().map_err(|_| "Invalid window height")?;
    let minimum = if browser { (1, 1) } else { (640, 480) };
    if !(minimum.0..=3840).contains(&width) || !(minimum.1..=2160).contains(&height) {
        return Err("Window size outside supported bounds");
    }
    Ok((width, height))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_canvas_accepts_phone_sizes_and_desktop_keeps_its_minimum() {
        for size in ["1x1", "844x390", "320x760"] {
            assert!(window_size(size, true).is_ok());
            assert!(window_size(size, false).is_err());
        }
        for browser in [true, false] {
            assert_eq!(window_size("640x480", browser), Ok((640, 480)));
            assert_eq!(window_size("3840x2160", browser), Ok((3840, 2160)));
            for invalid in [
                "",
                "800",
                "900xx500",
                "0x0",
                "-1x1",
                "3841x980",
                "1920x2161",
            ] {
                assert!(window_size(invalid, browser).is_err());
            }
        }
    }
}
