//! Heightmap import/export as 16-bit grayscale PNG (FR-DOC; M1).
//! 16 bits keeps quantization error below 1/65535 — invisible after the
//! renderer's height scaling — while staying openable in any image editor.

use crate::Heightmap;

impl Heightmap {
    /// Encode as 16-bit grayscale PNG. Values are clamped to [0, 1].
    pub fn to_png16(&self) -> Result<Vec<u8>, String> {
        let mut bytes = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut bytes, self.size, self.size);
            enc.set_color(png::ColorType::Grayscale);
            enc.set_depth(png::BitDepth::Sixteen);
            let mut writer = enc.write_header().map_err(|e| e.to_string())?;
            let mut raw = Vec::with_capacity(self.data.len() * 2);
            for h in &self.data {
                let v = (h.clamp(0.0, 1.0) * 65535.0).round() as u16;
                raw.extend_from_slice(&v.to_be_bytes());
            }
            writer.write_image_data(&raw).map_err(|e| e.to_string())?;
        }
        Ok(bytes)
    }

    /// Decode a square grayscale PNG (8- or 16-bit) into a heightmap.
    pub fn from_png(bytes: &[u8]) -> Result<Self, String> {
        let decoder = png::Decoder::new(bytes);
        let mut reader = decoder.read_info().map_err(|e| e.to_string())?;
        let mut buf = vec![0u8; reader.output_buffer_size()];
        let info = reader.next_frame(&mut buf).map_err(|e| e.to_string())?;
        if info.width != info.height {
            return Err(format!(
                "heightmap must be square, got {}×{}",
                info.width, info.height
            ));
        }
        if info.color_type != png::ColorType::Grayscale {
            return Err(format!(
                "heightmap must be grayscale, got {:?}",
                info.color_type
            ));
        }
        let n = (info.width * info.height) as usize;
        let data = match info.bit_depth {
            png::BitDepth::Eight => buf[..n].iter().map(|b| *b as f32 / 255.0).collect(),
            png::BitDepth::Sixteen => buf[..n * 2]
                .chunks_exact(2)
                .map(|c| u16::from_be_bytes([c[0], c[1]]) as f32 / 65535.0)
                .collect(),
            other => return Err(format!("unsupported bit depth {other:?}")),
        };
        Ok(Self {
            size: info.width,
            data,
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::{Heightmap, NoiseParams};

    #[test]
    fn png16_roundtrip() {
        let a = Heightmap::generate(64, &NoiseParams::default());
        let png = a.to_png16().unwrap();
        let b = Heightmap::from_png(&png).unwrap();
        assert_eq!(a.size, b.size);
        let max_err = a
            .data
            .iter()
            .zip(&b.data)
            .map(|(x, y)| (x - y).abs())
            .fold(0.0f32, f32::max);
        assert!(max_err <= 1.0 / 65535.0, "max_err {max_err}");
    }

    #[test]
    fn rejects_non_square() {
        let mut bytes = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut bytes, 4, 2);
            enc.set_color(png::ColorType::Grayscale);
            enc.set_depth(png::BitDepth::Eight);
            enc.write_header()
                .unwrap()
                .write_image_data(&[0; 8])
                .unwrap();
        }
        assert!(Heightmap::from_png(&bytes).is_err());
    }
}
