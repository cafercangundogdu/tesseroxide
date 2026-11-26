// Derived from Leptonica 1.87.0 (https://github.com/DanBloomberg/leptonica),
// BSD-2-Clause: src/webpio.c
//   Copyright (C) 2001 Leptonica.  All rights reserved.
// Translated to Rust and modified by the tesseroxide Authors. See NOTICE, section 2.

//! WebP -> [`Image`] (Leptonica `pixReadMemWebP`: libwebp `WebPDecodeRGBAInto`, default "fancy"
//! upsampling). Always 32 bpp; if alpha is present spp=4, otherwise the alpha byte is 255. libwebp does not
//! decode animated WebP with this call; it returns an error.
use super::{Image, ImageFormat, err, unsupported};
use crate::error::Result;

pub(super) fn decode(bytes: &[u8]) -> Result<Image> {
    let we = |e: image_webp::DecodingError| err::<Image>("webp", e).unwrap_err();
    let mut dec = image_webp::WebPDecoder::new(std::io::Cursor::new(bytes)).map_err(we)?;
    if dec.is_animated() {
        return unsupported("webp", "animated WebP");
    }
    let (w, h) = dec.dimensions();
    let (w, h) = (w as usize, h as usize);
    let alpha = dec.has_alpha();
    let n = if alpha { 4 } else { 3 };
    super::check_pix_create("webp", w, h, 32)?;
    let mut buf = vec![0u8; w * h * n];
    dec.read_image(&mut buf).map_err(we)?;
    let mut img = Image::new(w, h, 32);
    img.format = ImageFormat::WebP;
    if alpha {
        img.spp = 4;
    }
    for (o, p) in img.words_mut().iter_mut().zip(buf.chunks_exact(n)) {
        let a = if alpha { p[3] } else { 255 };
        *o = (p[0] as u32) << 24 | (p[1] as u32) << 16 | (p[2] as u32) << 8 | a as u32;
    }
    Ok(img)
}
