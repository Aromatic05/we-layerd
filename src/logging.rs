use tracing_subscriber::{fmt, EnvFilter};

pub fn init(log_level: Option<&str>, verbose: u8) {
    let explicit_level = log_level.map(str::trim).filter(|s| !s.is_empty()).or(match verbose {
        0 => None,
        1 => Some("debug"),
        _ => Some("trace"),
    });
    let filter = if let Some(level) = explicit_level {
        EnvFilter::new(format!(
            "we_layerd={level},wgpu=warn,wgpu_hal=warn,wgpu_core=warn,naga=warn"
        ))
    } else {
        EnvFilter::try_from_default_env().unwrap_or_else(|_| {
            EnvFilter::new("we_layerd=info,wgpu=warn,wgpu_hal=warn,wgpu_core=warn,naga=warn")
        })
    };
    fmt().with_env_filter(filter).with_target(true).init();
}
