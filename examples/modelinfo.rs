//! modelinfo <traineddata> [png] : network structure (Layer::describe), input shape; if png is given, PSM 13 recognition time.
//! For inspecting fuzz findings.
use std::time::Instant;
use tesseroxide::model::Model;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let m = Model::load(&a[1]).unwrap_or_else(|e| panic!("{e}"));
    let mut s = String::new();
    m.net.describe(0, &mut s);
    println!(
        "spec={} int_mode={} input_shape={:?} x_scale={} null_char={}",
        m.spec,
        m.int_mode,
        m.input_shape(),
        m.x_scale_factor(),
        m.null_char
    );
    print!("{s}");
    if let Some(p) = a.get(2) {
        let e = tesseroxide::Engine::load(&a[1]).unwrap();
        let img = tesseroxide::Pix::open(p).unwrap();
        let t = Instant::now();
        let r = e.session().recognize_line(
            &img,
            &tesseroxide::Options {
                tight_crop: false,
                ..Default::default()
            },
        );
        println!(
            "{:?} {:.1} ms",
            r.map(|o| o.text),
            t.elapsed().as_secs_f64() * 1e3
        );
    }
}
