//! `spike-server --socket NAME [--cols N --rows N] [-- SHELL ARGS...]`
use spike_server::run::{ServerConfig, run};

fn main() -> std::io::Result<()> {
    let mut args = std::env::args().skip(1);
    let mut cfg = ServerConfig {
        socket_name: "spike.sock".into(),
        shell: vec![std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into())],
        cols: 80,
        rows: 24,
    };
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--socket" => cfg.socket_name = args.next().expect("--socket needs a value"),
            "--cols" => {
                cfg.cols = args
                    .next()
                    .and_then(|v| v.parse().ok())
                    .expect("--cols needs a number")
            }
            "--rows" => {
                cfg.rows = args
                    .next()
                    .and_then(|v| v.parse().ok())
                    .expect("--rows needs a number")
            }
            "--" => {
                let rest: Vec<String> = args.by_ref().collect();
                if !rest.is_empty() {
                    cfg.shell = rest;
                }
            }
            other => panic!("unknown argument {other}"),
        }
    }
    run(cfg)
}
