use hydroxy_ui_core::HydroxyTheme;
use rune::{Cursor, El, Shape, canvas, col, el, row, text};

use crate::state::HydroxyUiState;
use crate::style::{FONT_XS, FONT_XS_BOLD, c};

fn piece_is_complete(
    piece_idx: usize,
    total_pieces: usize,
    completed_pieces: usize,
    bitfield: Option<&[u8]>,
) -> bool {
    if total_pieces > 0 && completed_pieces >= total_pieces {
        return true;
    }
    let Some(bf) = bitfield else {
        return false;
    };
    let byte_idx = piece_idx / 8;
    let bit_idx = 7 - (piece_idx % 8);
    bf.get(byte_idx)
        .is_some_and(|&byte| (byte & (1 << bit_idx)) != 0)
}

/// Builds a GPU-accelerated vector shape rendering a BitTorrent piece availability map
/// matching Flutter's `_PieceMapPainter` (piece-by-piece when `total <= width`, sub-pixel
/// density lerping when `total > width`).
pub fn build_piece_map_shape(
    total_pieces: usize,
    completed_pieces: usize,
    bitfield: Option<&[u8]>,
    width: f32,
    height: f32,
    t: &HydroxyTheme,
) -> Shape {
    let w = width.max(64.0);
    let h = height.max(4.0);
    let mut shape = Shape::new().view_box(w, h);

    if total_pieces == 0 {
        return shape;
    }

    let bg = t.piece_map_bg;
    let done = t.piece_map_completed;

    if completed_pieces >= total_pieces {
        shape = shape.fill(vec![[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]], c(done));
        return shape;
    }

    if (total_pieces as f32) <= w {
        let piece_w = w / total_pieces as f32;
        let show_gap = piece_w >= 4.0;
        let block_w = if show_gap {
            (piece_w - 1.0).clamp(1.0, piece_w)
        } else {
            piece_w
        };
        for i in 0..total_pieces {
            if piece_is_complete(i, total_pieces, completed_pieces, bitfield) {
                let x = i as f32 * piece_w;
                let x2 = x + block_w;
                shape = shape.fill(vec![[x, 0.0], [x2, 0.0], [x2, h], [x, h]], c(done));
            }
        }
    } else {
        // Bucket up to 360 horizontal columns so dense torrents stay lightweight on GPU.
        let buckets = (w.ceil() as usize).clamp(64, 360);
        let bucket_w = w / buckets as f32;
        for bx in 0..buckets {
            let start = (bx * total_pieces) / buckets;
            let end = (((bx + 1) * total_pieces) / buckets).clamp(start + 1, total_pieces);
            let count = end - start;
            if count == 0 {
                continue;
            }
            let mut done_in_bucket = 0usize;
            for p in start..end {
                if piece_is_complete(p, total_pieces, completed_pieces, bitfield) {
                    done_in_bucket += 1;
                }
            }
            if done_in_bucket > 0 {
                let density = done_in_bucket as f32 / count as f32;
                let col = bg.lerp(done, density);
                let x = bx as f32 * bucket_w;
                let x2 = x + bucket_w + 0.25;
                shape = shape.fill(vec![[x, 0.0], [x2, 0.0], [x2, h], [x, h]], c(col));
            }
        }
    }

    shape
}

pub fn piece_map_view(
    key: &str,
    total_pieces: usize,
    completed_pieces: usize,
    bitfield: Option<&[u8]>,
    height: f32,
    show_stats: bool,
    hover_frac: Option<f32>,
    t: &HydroxyTheme,
) -> El {
    let clamped_done = completed_pieces.min(total_pieces);
    let percent = if total_pieces > 0 {
        (clamped_done as f64 / total_pieces as f64 * 100.0).clamp(0.0, 100.0)
    } else {
        0.0
    };

    let shape = build_piece_map_shape(total_pieces, clamped_done, bitfield, 360.0, height, t);

    let hover_text = hover_frac.and_then(|frac| {
        if total_pieces == 0 {
            return None;
        }
        let idx = ((frac.clamp(0.0, 0.9999) * total_pieces as f32).floor() as usize)
            .min(total_pieces - 1);
        let is_done = piece_is_complete(idx, total_pieces, clamped_done, bitfield);
        Some(format!(
            "Piece #{idx} / {total_pieces} — {}",
            if is_done { "Downloaded" } else { "Missing" }
        ))
    });

    let bar = el()
        .key(key)
        .w_full()
        .h(height)
        .radius(3.0)
        .clip_rounded(3.0)
        .fill(c(t.piece_map_bg))
        .border(1.0, c(t.piece_map_border))
        .cursor(Cursor::Pointer)
        .on_pointer_move_local(|s: &mut HydroxyUiState, ev, _tx| {
            if ev.w > 0.0 {
                s.piece_map_hover_frac = Some((ev.x / ev.w).clamp(0.0, 1.0));
            }
        })
        .on_hover_change(|s: &mut HydroxyUiState, hovered, _tx| {
            if !hovered {
                s.piece_map_hover_frac = None;
            }
        })
        .child(canvas(shape).w_full().h_full());

    if !show_stats {
        return bar;
    }

    let left_label = hover_text
        .unwrap_or_else(|| format!("Availability: {clamped_done} / {total_pieces} pieces"));
    let pct_color = if percent >= 99.99 {
        c(t.accent_green)
    } else {
        c(t.accent_blue)
    };

    col().w_full().gap(4.0).child(bar).child(
        row()
            .w_full()
            .justify_between()
            .items_center()
            .child(
                text(left_label)
                    .font(FONT_XS)
                    .color(c(t.table_secondary_text)),
            )
            .child(
                text(format!("{percent:.1}%"))
                    .font(FONT_XS_BOLD)
                    .color(pct_color),
            ),
    )
}
