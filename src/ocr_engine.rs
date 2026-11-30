//! Built-in OCR (the ocrs engine, models embedded in the exe). Much better than the Windows OCR
//! engine on small UI text; Latin script only, so Windows OCR remains the fallback.

use crate::winutil::OcrLine;
use anyhow::{Result, anyhow};
use image::RgbaImage;
use ocrs::{ImageSource, OcrEngine, OcrEngineParams};
use rten_imageproc::BoundingRect;
use std::sync::OnceLock;

static DETECTION: &[u8] = include_bytes!("../assets/models/text-detection.onnx");
static RECOGNITION: &[u8] = include_bytes!("../assets/models/text-recognition.onnx");

fn engine() -> Result<&'static OcrEngine> {
    static ENGINE: OnceLock<Option<OcrEngine>> = OnceLock::new();
    ENGINE
        .get_or_init(|| {
            let det = rten::Model::load_static_slice(DETECTION).ok()?;
            let rec = rten::Model::load_static_slice(RECOGNITION).ok()?;
            OcrEngine::new(OcrEngineParams { detection_model: Some(det), recognition_model: Some(rec), ..Default::default() }).ok()
        })
        .as_ref()
        .ok_or_else(|| anyhow!("the built-in OCR models failed to load"))
}

/// Recognise text lines; positions are in pixels of `img`. Small images are enlarged first.
pub fn lines(img: &RgbaImage, scale: u32) -> Result<Vec<OcrLine>> {
    let eng = engine()?;
    let src = if scale > 1 {
        image::imageops::resize(img, img.width() * scale, img.height() * scale, image::imageops::FilterType::CatmullRom)
    } else {
        img.clone()
    };
    let rgb = image::DynamicImage::ImageRgba8(src).into_rgb8();
    let input = eng.prepare_input(ImageSource::from_bytes(rgb.as_raw(), rgb.dimensions()).map_err(|e| anyhow!("{e}"))?).map_err(|e| anyhow!("{e}"))?;
    let words = eng.detect_words(&input).map_err(|e| anyhow!("{e}"))?;
    let line_rects = eng.find_text_lines(&input, &words);
    let texts = eng.recognize_text(&input, &line_rects).map_err(|e| anyhow!("{e}"))?;
    let f = scale as f32;
    let mut out = vec![];
    for (rects, text) in line_rects.iter().zip(texts) {
        let Some(text) = text else { continue };
        let t = text.to_string();
        if t.trim().is_empty() || rects.is_empty() {
            continue;
        }
        let (mut x, mut y, mut hs) = (f32::MAX, f32::MAX, vec![]);
        for r in rects {
            let b = r.bounding_rect();
            x = x.min(b.left());
            y = y.min(b.top());
            hs.push(b.height());
        }
        hs.sort_by(|a, b| a.partial_cmp(b).unwrap());
        out.push(OcrLine { text: t.trim().to_string(), height: hs[hs.len() / 2] / f, y: y / f, x: x / f });
    }
    Ok(out)
}
