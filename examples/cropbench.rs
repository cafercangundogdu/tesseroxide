//! cropbench <png>... : PSM 7 crop (`engine::tight_boxes`) timing; env REPS (default 20).
//! Best times per line are summed (stable measurement on a noisy machine).
fn main() {
    let reps: usize = std::env::var("REPS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(20);
    let imgs: Vec<tesseroxide::Pix> = std::env::args()
        .skip(1)
        .map(|p| tesseroxide::Pix::open(&p).expect("image"))
        .collect();
    let mut best_sum = 0.0;
    let mut n_boxes = 0;
    for img in &imgs {
        let mut best = f64::MAX;
        for _ in 0..reps {
            let t = std::time::Instant::now();
            let b = tesseroxide::engine::tight_boxes(img);
            best = best.min(t.elapsed().as_secs_f64() * 1e3);
            n_boxes += b.len();
        }
        best_sum += best;
    }
    println!(
        "{} lines, best crop average {:.4} ms/line ({} boxes)",
        imgs.len(),
        best_sum / imgs.len().max(1) as f64,
        n_boxes / reps.max(1)
    );
}
