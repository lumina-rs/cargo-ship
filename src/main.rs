use cargo_ship::config::{Platform, ShipConfig};
use cargo_ship::pipeline::{PipelineEvent, ShipPipeline};
use clap::{Parser, Subcommand};
use std::path::PathBuf;
use std::process;

#[derive(Parser)]
#[command(
    name = "cargo-ship",
    version,
    about = "Build, bundle, sign, and distribute Rust applications"
)]
struct Cli {
    /// When invoked as `cargo ship`, cargo passes "ship" as the first arg.
    #[arg(hide = true)]
    _cargo_subcommand: Option<String>,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Run the full build → bundle → sign → package pipeline.
    Build {
        /// Target platform (macos, windows, linux, web). Defaults to current OS.
        #[arg(short, long)]
        platform: Option<String>,

        /// Path to Ship.toml. Defaults to ./Ship.toml.
        #[arg(short, long)]
        config: Option<PathBuf>,

        /// Project directory (containing Cargo.toml). Defaults to current directory.
        #[arg(short = 'd', long)]
        project_dir: Option<PathBuf>,
    },

    /// Preview the pipeline steps without running anything.
    DryRun {
        /// Target platform.
        #[arg(short, long)]
        platform: Option<String>,

        /// Path to Ship.toml.
        #[arg(short, long)]
        config: Option<PathBuf>,
    },

    /// Initialize a Ship.toml in the current project.
    Init {
        /// Project directory.
        #[arg(short = 'd', long)]
        project_dir: Option<PathBuf>,
    },

    /// Check which target platforms this host can build.
    Doctor {
        /// Check a single platform (macos, windows, linux, web). Omit to check all.
        #[arg(short, long)]
        platform: Option<String>,

        /// Optional path to Ship.toml so config-specific tools are checked.
        #[arg(short, long)]
        config: Option<PathBuf>,

        /// Project directory (used to locate Ship.toml if present).
        #[arg(short = 'd', long)]
        project_dir: Option<PathBuf>,
    },
}

fn main() {
    env_logger::init();

    let cli = Cli::parse();

    let result = match cli.command {
        Commands::Build {
            platform,
            config,
            project_dir,
        } => cmd_build(platform, config, project_dir),
        Commands::DryRun { platform, config } => cmd_dry_run(platform, config),
        Commands::Init { project_dir } => cmd_init(project_dir),
        Commands::Doctor {
            platform,
            config,
            project_dir,
        } => cmd_doctor(platform, config, project_dir),
    };

    if let Err(e) = result {
        eprintln!("error: {e}");
        process::exit(1);
    }
}

fn detect_platform() -> Platform {
    Platform::host()
}

fn parse_platform(s: &str) -> Result<Platform, String> {
    match s.to_lowercase().as_str() {
        "macos" | "mac" | "darwin" => Ok(Platform::Macos),
        "windows" | "win" => Ok(Platform::Windows),
        "linux" => Ok(Platform::Linux),
        "web" | "wasm" => Ok(Platform::Web),
        other => Err(format!("unknown platform: {other}")),
    }
}

fn load_config(
    config_path: Option<PathBuf>,
    project_dir: &std::path::Path,
) -> Result<ShipConfig, Box<dyn std::error::Error>> {
    let path = config_path.unwrap_or_else(|| project_dir.join("Ship.toml"));

    if !path.exists() {
        return Err(format!(
            "Ship.toml not found at {}. Run `cargo ship init` to create one.",
            path.display()
        )
        .into());
    }

    let contents = std::fs::read_to_string(&path)?;
    let config: ShipConfig = toml::from_str(&contents)?;

    // Print config validation warnings
    let warnings = cargo_ship::config::validate_config(&config);
    for w in &warnings {
        eprintln!("warning: {}", w.message);
    }

    Ok(config)
}

fn cmd_build(
    platform: Option<String>,
    config_path: Option<PathBuf>,
    project_dir: Option<PathBuf>,
) -> Result<(), Box<dyn std::error::Error>> {
    let project_dir = match project_dir {
        Some(dir) => dir,
        None => std::env::current_dir()?,
    };
    let platform = match platform {
        Some(p) => parse_platform(&p)?,
        None => detect_platform(),
    };

    let config = load_config(config_path, &project_dir)?;

    println!(
        "cargo-ship: building {} v{} for {}",
        config.package.name,
        config.package.version,
        platform.as_str()
    );

    let pipeline = ShipPipeline::new(config)
        .project_dir(&project_dir)
        .on_progress(|event: PipelineEvent| {
            println!("{event}");
        });

    let outputs = pipeline.run(platform)?;

    println!();
    println!("Artifacts:");
    for output in &outputs {
        let size_mb = output.size_bytes as f64 / 1_048_576.0;
        println!(
            "  {} ({}) — {:.1} MB",
            output.path.display(),
            output.format,
            size_mb
        );
    }

    Ok(())
}

fn cmd_dry_run(
    platform: Option<String>,
    config_path: Option<PathBuf>,
) -> Result<(), Box<dyn std::error::Error>> {
    let project_dir = std::env::current_dir()?;
    let platform = match platform {
        Some(p) => parse_platform(&p)?,
        None => detect_platform(),
    };

    let config = load_config(config_path, &project_dir)?;
    let pipeline = ShipPipeline::new(config);
    let steps = pipeline.dry_run(platform);

    println!("Pipeline steps for {}:", platform.as_str());
    for step in &steps {
        println!("  {} — {}", step.stage, step.description);
        for hook in &step.hooks_after {
            println!("    hook: {hook}");
        }
    }

    Ok(())
}

fn cmd_init(project_dir: Option<PathBuf>) -> Result<(), Box<dyn std::error::Error>> {
    let project_dir = match project_dir {
        Some(dir) => dir,
        None => std::env::current_dir()?,
    };
    let result = cargo_ship::init::init_ship_toml(&project_dir)?;
    println!("Created {}", result.ship_toml_path.display());
    Ok(())
}

fn cmd_doctor(
    platform: Option<String>,
    config_path: Option<PathBuf>,
    project_dir: Option<PathBuf>,
) -> Result<(), Box<dyn std::error::Error>> {
    let project_dir = match project_dir {
        Some(dir) => dir,
        None => std::env::current_dir()?,
    };

    let config = match config_path {
        Some(path) => Some(load_config(Some(path), &project_dir)?),
        None if project_dir.join("Ship.toml").exists() => Some(load_config(None, &project_dir)?),
        None => None,
    };

    let reports = match platform {
        Some(p) => vec![cargo_ship::preflight::preflight(
            parse_platform(&p)?,
            config.as_ref(),
        )],
        None => cargo_ship::preflight::preflight_all(config.as_ref()),
    };

    for report in &reports {
        print!("{report}");
    }

    Ok(())
}
