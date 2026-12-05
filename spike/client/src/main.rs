//! `spike_client [--connect NAME | --inproc] [--shape-rows] [--metrics FILE] [--screenshot FILE MS] [-- SHELL ARGS...]`
use spike_client::app::TermApp;
use spike_client::link::LinkMode;

fn main() -> eframe::Result {
    let mut args = std::env::args().skip(1);
    let mut connect: Option<String> = None;
    let mut shape_rows = false;
    let mut screenshot: Option<(std::path::PathBuf, std::time::Duration)> = None;
    let mut shell = vec![std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into())];
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--connect" => connect = Some(args.next().expect("--connect needs a socket name")),
            "--inproc" => connect = None,
            "--shape-rows" => shape_rows = true,
            "--screenshot" => {
                let path = args.next().expect("--screenshot needs FILE");
                let ms: u64 = args
                    .next()
                    .and_then(|v| v.parse().ok())
                    .expect("--screenshot needs FILE MS");
                screenshot = Some((path.into(), std::time::Duration::from_millis(ms)));
            }
            "--metrics" => {
                let _ = args.next();
            }
            "--" => {
                let rest: Vec<String> = args.by_ref().collect();
                if !rest.is_empty() {
                    shell = rest;
                }
            }
            other => panic!("unknown argument {other}"),
        }
    }
    let mode = match connect {
        Some(name) => LinkMode::Socket(name),
        None => LinkMode::InProc { shell },
    };
    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([900.0, 560.0])
            .with_title("spike-client"),
        ..Default::default()
    };
    eframe::run_native(
        "spike-client",
        options,
        Box::new(move |cc| {
            let mut app = TermApp::new(cc, mode, shape_rows)?;
            if let Some((path, after)) = screenshot {
                app = app.with_screenshot(path, after);
            }
            Ok(Box::new(app))
        }),
    )
}
