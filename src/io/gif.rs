// Derived from Leptonica 1.87.0 (https://github.com/DanBloomberg/leptonica),
// BSD-2-Clause: src/gifio.c
//   Copyright (C) 2001 Leptonica.  All rights reserved.
// Translated to Rust and modified by the tesseroxide Authors. See NOTICE, section 2.

//! GIF -> [`Image`] (Leptonica `gifToPix`, giflib `DGifSlurp`): only the first (and sole) frame; if there are
//! multiple frames, error like Leptonica. Image size is taken from the frame descriptor (screen size and frame
//! position are treated as absent); depth is chosen from the palette size (<=2: 1, <=4: 2, <=16: 4, else 8 bpp), palette kept.
use super::{Image, ImageFormat, err};
use crate::error::Result;

pub(super) fn decode(bytes: &[u8]) -> Result<Image> {
    let ge = |e: gif::DecodingError| super::err::<Image>("gif", e).unwrap_err();
    let mut opts = gif::DecodeOptions::new();
    opts.set_color_output(gif::ColorOutput::Indexed);
    opts.set_memory_limit(gif::MemoryLimit::Unlimited);
    let mut dec = opts.read_info(bytes).map_err(ge)?;
    let global: Option<Vec<u8>> = dec.global_palette().map(|p| p.to_vec());
    type Frame = (usize, usize, Vec<u8>, Option<Vec<u8>>);
    let mut first: Option<Frame> = None;
    let mut count = 0;
    while let Some(f) = dec.next_frame_info().map_err(ge)? {
        count += 1;
        if first.is_none() {
            let (w, h, local) = (f.width as usize, f.height as usize, f.palette.clone());
            // Leptonica pixCreate limits before the buffer is allocated (d from the palette; see the choice below)
            let ncolors = local
                .as_ref()
                .or(global.as_ref())
                .map_or(256, |p| p.len() / 3);
            if w > 0 && h > 0 {
                // giflib `DGifSlurp`: one byte per pixel whatever the depth, at most INT_MAX
                if w > i32::MAX as usize / h {
                    return err("gif", format!("image too large ({w}x{h})"));
                }
                super::check_pix_create("gif", w, h, depth_for(ncolors))?;
            }
            let mut raster = super::try_zeroed("gif", dec.buffer_size())?;
            dec.read_into_buffer(&mut raster).map_err(ge)?;
            first = Some((w, h, raster, local));
        }
    }
    if count > 1 {
        return err("gif", format!("{count} frames; animation not supported"));
    }
    let Some((w, h, raster, local)) = first else {
        return err("gif", "no image");
    };
    if w == 0 || h == 0 {
        return err("gif", "invalid size");
    }
    let Some(pal) = local.or(global) else {
        return err("gif", "no palette");
    };
    let ncolors = pal.len() / 3;
    if ncolors == 0 || ncolors > 256 {
        return err("gif", "invalid palette");
    }
    let d = depth_for(ncolors) as u8;
    let mut img = Image::try_new("gif", w, h, d)?;
    img.format = ImageFormat::Gif;
    img.cmap = Some(
        pal.chunks_exact(3)
            .map(|c| [c[0], c[1], c[2], 255])
            .collect(),
    );
    for (y, src) in raster.chunks(w).enumerate().take(h) {
        let vals: Vec<u32> = src
            .iter()
            .map(|&v| {
                if d == 1 {
                    (v != 0) as u32
                } else {
                    v as u32 & ((1u32 << d) - 1)
                }
            })
            .collect();
        if vals.len() == w {
            img.set_row_values(y, &vals);
        } else {
            let mut full = vals;
            full.resize(w, 0);
            img.set_row_values(y, &full);
        }
    }
    super::check_cmap(&img)?;
    Ok(img)
}

/// Leptonica `gifToPix`: depth based on the palette size.
fn depth_for(ncolors: usize) -> u32 {
    match ncolors {
        0..=2 => 1,
        3..=4 => 2,
        5..=16 => 4,
        _ => 8,
    }
}
