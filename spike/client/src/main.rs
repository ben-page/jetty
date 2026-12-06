//! `spike_client [--connect NAME | --inproc] [--maximized] [--shape-rows] [--metrics FILE] [--screenshot FILE MS] [--send TEXT] [-- SHELL ARGS...]`
use spike_client::app::TermApp;
use spike_client::link::LinkMode;

fn main() -> eframe::Result {
    let mut args = std::env::args().skip(1);
    let mut connect: Option<String> = None;
    let mut shape_rows = false;
    let mut maximized = false;
    let mut screenshot: Option<(std::path::PathBuf, std::time::Duration)> = None;
    let mut metrics: Option<std::path::PathBuf> = None;
    let mut send: Option<Vec<u8>> = None;
    let mut shell = vec![std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into())];
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--connect" => connect = Some(args.next().expect("--connect needs a socket name")),
            "--inproc" => connect = None,
            "--shape-rows" => shape_rows = true,
            "--maximized" => maximized = true,
            "--screenshot" => {
                let path = args.next().expect("--screenshot needs FILE");
                let ms: u64 = args
                    .next()
                    .and_then(|v| v.parse().ok())
                    .expect("--screenshot needs FILE MS");
                screenshot = Some((path.into(), std::time::Duration::from_millis(ms)));
            }
            "--metrics" => metrics = Some(args.next().expect("--metrics needs FILE").into()),
            "--send" => send = Some(unescape(&args.next().expect("--send needs TEXT"))),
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
            .with_title("spike-client")
            .with_maximized(maximized),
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
            if let Some(path) = metrics {
                app = app.with_metrics(path);
            }
            if let Some(bytes) = send {
                app = app.with_send_on_start(bytes);
            }
            Ok(Box::new(app))
        }),
    )
}

/// Supports `\n`, `\r` and `\t` escapes in `--send`.
fn unescape(s: &str) -> Vec<u8> {
    s.replace("\\n", "\n")
        .replace("\\r", "\r")
        .replace("\\t", "\t")
        .into_bytes()
}
