//! The link as a picture for the phone's camera.

use qrcodegen::QrCodeEcc;

/// A QR code: a square of dark and light modules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QrCode {
    /// Modules on each side.
    pub size: usize,
    /// Row by row from the top left; true is dark.
    pub modules: Vec<bool>,
}

/// The QR code of `text`, or `None` when it is too long for one.
pub fn qr_code(text: &str) -> Option<QrCode> {
    let code = qrcodegen::QrCode::encode_text(text, QrCodeEcc::Medium).ok()?;
    let side = code.size();
    let modules = (0..side).flat_map(|y| (0..side).map(move |x| (x, y)));
    Some(QrCode {
        size: usize::try_from(side).ok()?,
        modules: modules.map(|(x, y)| code.get_module(x, y)).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_becomes_a_square_with_the_marks_in_its_corners() {
        let code = qr_code("https://mac.example.ts.net:47590/#key").expect("a short text");
        assert_eq!(code.modules.len(), code.size * code.size);
        let is_dark = |x: usize, y: usize| code.modules[y * code.size + x];
        let far = code.size - 7;
        for (left, top) in [(0, 0), (far, 0), (0, far)] {
            assert!((0..7).all(|step| is_dark(left + step, top) && is_dark(left, top + step)));
            assert!(!is_dark(left + 1, top + 1) && is_dark(left + 3, top + 3));
        }
        assert_eq!(qr_code(&"x".repeat(5000)), None, "too long");
    }
}
