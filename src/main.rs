//! CLI entrypoint for `cargo-ship`.

use cargo_ship::ci::{self, CiOptions, CiProvider};
use cargo_ship::config::{Platform, ShipConfig};
use cargo_ship::pipeline::{PipelineEvent, ShipPipeline, format_dry_run};
use clap::{Args, Parser, Subcommand, ValueEnum};
use std::path::PathBuf;
use std::process;

#[derive(Clone, Copy, ValueEnum)]
enum CiProviderArg {
    /// GitHub Actions (.github/workflows/release.yml)
    Github,
    /// GitLab CI (.gitlab-ci.yml)
    Gitlab,
}

impl From<CiProviderArg> for CiProvider {
    fn from(arg: CiProviderArg) -> Self {
        match arg {
            CiProviderArg::Github => CiProvider::GitHub,
            CiProviderArg::Gitlab => CiProvider::GitLab,
        }
    }
}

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

/// Per-run build override flags shared by `build` and `dry-run`.
#[derive(Args, Default)]
struct BuildOverrideArgs {
    /// Override output package formats (repeatable or comma-separated, e.g. --format app,dmg).
    #[arg(long = "format", value_delimiter = ',')]
    formats: Vec<String>,

    /// Disable macOS universal binary (`lipo`) compilation for fast local builds.
    #[arg(long)]
    no_universal: bool,

    /// Skip code signing and notarization for local test bundles.
    #[arg(long)]
    no_sign: bool,

    /// Override `[build].profile` (e.g. `dev`, `release`, `dist`).
    #[arg(long)]
    profile: Option<String>,

    /// Override the Rust compilation target triple (e.g. `aarch64-pc-windows-msvc`).
    #[arg(long)]
    target: Option<String>,

    /// Override the output directory (defaults to `<target-dir>/ship`).
    #[arg(long)]
    output_dir: Option<PathBuf>,

    /// Emit `SHA256SUMS.txt` alongside built artifacts in the output directory.
    #[arg(long)]
    checksums: bool,
}

impl BuildOverrideArgs {
    fn apply(self, mut pipeline: ShipPipeline) -> ShipPipeline {
        if !self.formats.is_empty() {
            pipeline = pipeline.formats(self.formats);
        }
        if self.no_universal {
            pipeline = pipeline.no_universal(true);
        }
        if self.no_sign {
            pipeline = pipeline.no_sign(true);
        }
        if let Some(profile) = self.profile {
            pipeline = pipeline.profile(profile);
        }
        if let Some(target) = self.target {
            pipeline = pipeline.target(target);
        }
        if let Some(output_dir) = self.output_dir {
            pipeline = pipeline.output_dir(output_dir);
        }
        if self.checksums {
            pipeline = pipeline.checksums(true);
        }
        pipeline
    }
}

#[derive(Subcommand)]
enum Commands {
    /// Run the full build → bundle → sign → package pipeline.
    Build {
        /// Target platform (macos, windows, linux, web). Defaults to current OS.
        #[arg(short, long)]
        platform: Option<String>,

        /// Path to Ship.toml or Cargo.toml. Defaults to Ship.toml or [package.metadata.ship].
        #[arg(short, long)]
        config: Option<PathBuf>,

        /// Project directory (containing Cargo.toml). Defaults to current directory.
        #[arg(short = 'd', long)]
        project_dir: Option<PathBuf>,

        #[command(flatten)]
        overrides: BuildOverrideArgs,
    },

    /// Preview the pipeline steps without running anything.
    DryRun {
        /// Target platform.
        #[arg(short, long)]
        platform: Option<String>,

        /// Path to Ship.toml or Cargo.toml.
        #[arg(short, long)]
        config: Option<PathBuf>,

        /// Project directory (containing Cargo.toml). Defaults to current directory.
        #[arg(short = 'd', long)]
        project_dir: Option<PathBuf>,

        #[command(flatten)]
        overrides: BuildOverrideArgs,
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

        /// Optional path to Ship.toml or Cargo.toml so config-specific tools are checked.
        #[arg(short, long)]
        config: Option<PathBuf>,

        /// Project directory (used to locate Ship.toml or [package.metadata.ship] if present).
        #[arg(short = 'd', long)]
        project_dir: Option<PathBuf>,
    },

    /// Generate a CI/CD release workflow (GitHub Actions or GitLab CI).
    Ci {
        /// CI provider (`github` or `gitlab`).
        #[arg(value_enum)]
        provider: CiProviderArg,

        /// Comma-separated target platforms (macos, windows, linux, web).
        #[arg(short, long, value_delimiter = ',')]
        platforms: Vec<String>,

        /// Path to Ship.toml or Cargo.toml. Defaults to auto-detection in project-dir.
        #[arg(short, long)]
        config: Option<PathBuf>,

        /// Project directory. Defaults to current directory.
        #[arg(short = 'd', long)]
        project_dir: Option<PathBuf>,

        /// Write the generated workflow to a custom file path.
        #[arg(short, long)]
        output: Option<PathBuf>,

        /// Overwrite an existing workflow file.
        #[arg(short, long)]
        force: bool,

        /// Print the generated workflow to stdout instead of writing a file.
        #[arg(long)]
        stdout: bool,

        /// Pin a specific cargo-ship-cli version in the workflow.
        #[arg(long)]
        ship_version: Option<String>,

        /// GitHub Homebrew tap repository (`owner/homebrew-tap`) for publishing a macOS Cask.
        #[arg(long)]
        homebrew_tap: Option<String>,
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
            overrides,
        } => cmd_build(platform, config, project_dir, overrides),
        Commands::DryRun {
            platform,
            config,
            project_dir,
            overrides,
        } => cmd_dry_run(platform, config, project_dir, overrides),
        Commands::Init { project_dir } => cmd_init(project_dir),
        Commands::Doctor {
            platform,
            config,
            project_dir,
        } => cmd_doctor(platform, config, project_dir),
        Commands::Ci {
            provider,
            platforms,
            config,
            project_dir,
            output,
            force,
            stdout,
            ship_version,
            homebrew_tap,
        } => cmd_ci(
            provider.into(),
            platforms,
            config,
            project_dir,
            output,
            force,
            stdout,
            ship_version,
            homebrew_tap,
        ),
    };

    if let Err(e) = result {
        eprintln!("error: {e}");
        process::exit(1);
    }
}

fn load_config(
    config_path: Option<PathBuf>,
    project_dir: &std::path::Path,
) -> Result<ShipConfig, Box<dyn std::error::Error>> {
    let config = match config_path {
        Some(path) => ShipConfig::load_with_project_dir(&path, project_dir)?,
        None => ShipConfig::load_from_dir(project_dir)?,
    };

    // Print config validation warnings
    let warnings = cargo_ship::config::validate_config(&config);
    for w in &warnings {
        eprintln!("warning: {}", w.message);
    }

    Ok(config)
}

fn load_optional_config(
    config_path: Option<PathBuf>,
    project_dir: &std::path::Path,
) -> Result<Option<ShipConfig>, Box<dyn std::error::Error>> {
    match config_path {
        Some(path) => Ok(Some(load_config(Some(path), project_dir)?)),
        None => {
            let Some(config) = ShipConfig::load_optional_from_dir(project_dir)? else {
                return Ok(None);
            };
            let warnings = cargo_ship::config::validate_config(&config);
            for w in &warnings {
                eprintln!("warning: {}", w.message);
            }
            Ok(Some(config))
        }
    }
}

fn cmd_build(
    platform: Option<String>,
    config_path: Option<PathBuf>,
    project_dir: Option<PathBuf>,
    overrides: BuildOverrideArgs,
) -> Result<(), Box<dyn std::error::Error>> {
    let project_dir = match project_dir {
        Some(dir) => dir,
        None => std::env::current_dir()?,
    };
    let platform = Platform::resolve(platform.as_deref())?;

    let config = load_config(config_path, &project_dir)?;

    println!(
        "cargo-ship: building {} v{} for {}",
        config.package.name,
        config.package.version,
        platform.as_str()
    );

    let pipeline = overrides.apply(
        ShipPipeline::new(config)
            .project_dir(&project_dir)
            .on_progress(|event: PipelineEvent| {
                println!("{event}");
            }),
    );

    let outputs = pipeline.run(platform)?;

    println!();
    println!("Artifacts:");
    for output in &outputs {
        println!("  {output}");
    }

    Ok(())
}

fn cmd_dry_run(
    platform: Option<String>,
    config_path: Option<PathBuf>,
    project_dir: Option<PathBuf>,
    overrides: BuildOverrideArgs,
) -> Result<(), Box<dyn std::error::Error>> {
    let project_dir = match project_dir {
        Some(dir) => dir,
        None => std::env::current_dir()?,
    };
    let platform = Platform::resolve(platform.as_deref())?;

    let config = load_config(config_path, &project_dir)?;
    let pipeline = overrides.apply(ShipPipeline::new(config).project_dir(&project_dir));
    let steps = pipeline.dry_run(platform);

    println!("{}", format_dry_run(platform, &steps));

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

    let config = load_optional_config(config_path, &project_dir)?;

    let reports = match platform {
        Some(p) => vec![cargo_ship::preflight::preflight(
            p.parse()?,
            config.as_ref(),
        )],
        None => cargo_ship::preflight::preflight_all(config.as_ref()),
    };

    for report in &reports {
        print!("{report}");
    }

    if let Some(warning) =
        cargo_ship::preflight::release_profile_warning(&project_dir, config.as_ref())
    {
        eprintln!("warning: {warning}");
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn cmd_ci(
    provider: CiProvider,
    platform_args: Vec<String>,
    config_path: Option<PathBuf>,
    project_dir: Option<PathBuf>,
    output: Option<PathBuf>,
    force: bool,
    stdout: bool,
    ship_version: Option<String>,
    homebrew_tap: Option<String>,
) -> Result<(), Box<dyn std::error::Error>> {
    let project_dir = match project_dir {
        Some(dir) => dir,
        None => std::env::current_dir()?,
    };

    let config = load_optional_config(config_path, &project_dir)?;

    let platforms = platform_args
        .iter()
        .map(|s| s.parse::<Platform>())
        .collect::<Result<Vec<_>, _>>()?;

    let mut options = CiOptions::default();
    options.platforms = platforms;
    options.output_path = output;
    options.force = force;
    options.cargo_ship_version = ship_version;
    options.homebrew_tap = homebrew_tap;

    if stdout {
        let yaml = ci::render_workflow(provider, config.as_ref(), &options)?;
        print!("{yaml}");
    } else {
        let result = ci::write_workflow(provider, &project_dir, config.as_ref(), &options)?;
        let list: Vec<&str> = result.platforms.iter().map(Platform::as_str).collect();
        println!(
            "Created {} ({}, platforms: {})",
            result.output_path.display(),
            provider.as_str(),
            list.join(", ")
        );
    }

    Ok(())
}
