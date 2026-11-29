use std::process::ExitCode;
use std::sync::Arc;

use anyhow::Result;
use tracing::info;

use tftp_ng::cli::Cli;
use tftp_ng::config::{Config, default_config_path};
use tftp_ng::diag::{self, Level};
use tftp_ng::supervisor::{RunConfig, Supervisor};
use tftp_ng::{DISPLAY_NAME, VERSION, app, logging, net};

fn main() -> ExitCode {
    match run() {
        Ok(code) => code,
        Err(e) => {
            eprintln!(
                "{}",
                tftp_ng::trf!(
                    "{DISPLAY_NAME}: Fehler: {e:#}",
                    "{DISPLAY_NAME}: error: {e:#}"
                )
            );
            ExitCode::FAILURE
        }
    }
}

/// Wurde die Exe per Doppelklick gestartet, gehört das Konsolenfenster nur uns –
/// im GUI-Modus wird es dann geschlossen. Aus einem Terminal gestartet bleibt es.
#[cfg(all(windows, feature = "gui"))]
fn release_own_console() {
    use windows_sys::Win32::System::Console::{FreeConsole, GetConsoleProcessList};
    let mut pids = [0u32; 2];
    // SAFETY: Puffer und Länge passen zusammen; beide Funktionen haben keine weiteren Vorbedingungen.
    unsafe {
        if GetConsoleProcessList(pids.as_mut_ptr(), pids.len() as u32) == 1 {
            FreeConsole();
        }
    }
}

fn run() -> Result<ExitCode> {
    let started = std::time::Instant::now();
    let cli = Cli::parse_localized();

    if cli.list_interfaces {
        for iface in net::list_ipv4_interfaces()? {
            println!(
                "{iface}{}",
                if iface.is_loopback {
                    "  [loopback]"
                } else {
                    ""
                }
            );
        }
        return Ok(ExitCode::SUCCESS);
    }

    let config_path = cli.config.clone().unwrap_or_else(default_config_path);
    let mut loaded = Config::load_or_create(&config_path)?;
    tftp_ng::i18n::set(cli.lang.unwrap_or(loaded.config.language));

    if cli.list_profiles {
        for (name, p) in &loaded.config.profiles {
            let marker = if *name == loaded.config.active_profile {
                "*"
            } else {
                " "
            };
            println!("{marker} {name:<20} {}", p.display_description());
        }
        return Ok(ExitCode::SUCCESS);
    }

    let (profile_name, profile) = loaded.config.profile(cli.profile.as_deref())?;
    let (profile_name, mut profile) = (profile_name.to_string(), profile.clone());
    let disk_profile = profile.clone();
    cli.apply_overrides(&mut profile)?;

    if cli.download_ipxe {
        let root = profile.resolved_root(loaded.base_dir());
        let plan = tftp_ng::fetch::plan(&profile.dhcp.boot);
        println!(
            "{}",
            tftp_ng::trf!(
                "Lade {} Dateien nach {} …",
                "Downloading {} files to {} …",
                plan.len(),
                root.display()
            )
        );
        let mut failed = false;
        for (name, res) in tftp_ng::fetch::download_all(&root, &plan) {
            match res {
                Ok(tftp_ng::fetch::Fetched::Written { size, .. }) => {
                    println!("  OK      {name} ({})", tftp_ng::servers::human_bytes(size))
                }
                Ok(tftp_ng::fetch::Fetched::Kept(_)) => println!(
                    "  {} {name}",
                    tftp_ng::tr!("VORHANDEN, nicht ersetzt:", "EXISTS, not replaced:")
                ),
                Err(e) => {
                    failed = true;
                    println!("  {} {name}: {e:#}", tftp_ng::tr!("FEHLER", "ERROR"));
                }
            }
        }
        return Ok(if failed {
            ExitCode::FAILURE
        } else {
            ExitCode::SUCCESS
        });
    }

    let gui = cfg!(feature = "gui") && !cli.headless && !cli.probe;
    #[cfg(all(windows, feature = "gui"))]
    if gui {
        release_own_console();
    }

    let logs = logging::init(
        profile.resolved_log_file(loaded.base_dir()).as_deref(),
        cli.verbose,
    )?;
    info!(target: "core", "{DISPLAY_NAME} {VERSION} – {} – {}", tftp_ng::COPYRIGHT, tftp_ng::LICENSE);
    for name in &loaded.added_profiles {
        info!(target: "core", "{}", tftp_ng::trf!(
            "Neues Standardprofil nachgetragen: {name}",
            "New default profile added: {name}"
        ));
    }
    if loaded.created {
        info!(target: "core", "{}", tftp_ng::trf!(
            "Standardkonfiguration angelegt: {}",
            "Default configuration created: {}",
            loaded.path.display()
        ));
    } else {
        info!(target: "core", "{}", tftp_ng::trf!(
            "Konfiguration: {}",
            "Configuration: {}",
            loaded.path.display()
        ));
    }

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_name("tftp-ng")
        .build()?;

    if cli.probe {
        let report = runtime.block_on(diag::run_probe(&profile, &[]));
        println!(
            "{}",
            tftp_ng::trf!(
                "\n{DISPLAY_NAME} Self-Check (Profil '{profile_name}')\n",
                "\n{DISPLAY_NAME} self-check (profile '{profile_name}')\n"
            )
        );
        print!("{report}");
        return Ok(match report.worst() {
            Level::Error => ExitCode::from(2),
            Level::Warn => ExitCode::from(1),
            _ => ExitCode::SUCCESS,
        });
    }

    let supervisor = Arc::new(Supervisor::new(runtime.handle().clone(), logs));
    let base_dir = loaded.base_dir().to_path_buf();

    if !gui {
        let rc = RunConfig {
            profile_name,
            profile,
            base_dir,
        };
        app::run_headless(&supervisor, &rc)?;
        return Ok(ExitCode::SUCCESS);
    }

    #[cfg(feature = "gui")]
    {
        // CLI-Overrides gelten nur für die Sitzung: „Speichern“ schreibt die Dateiwerte zurück,
        // solange der Nutzer die betroffenen Felder nicht selbst ändert.
        let overrides = cli.has_overrides().then(|| tftp_ng::cli::SessionOverrides {
            profile: profile_name.clone(),
            disk: disk_profile,
            session: profile.clone(),
            disk_active: (cli.profile.is_some() && loaded.config.active_profile != profile_name)
                .then(|| loaded.config.active_profile.clone()),
        });
        loaded.config.profiles.insert(profile_name.clone(), profile);
        let init = tftp_ng::gui::GuiInit {
            started,
            config: loaded.config,
            config_path: loaded.path,
            profile_name,
            overrides,
            supervisor: supervisor.clone(),
        };
        let result = tftp_ng::gui::run(init);
        supervisor.stop();
        result?;
    }
    #[cfg(not(feature = "gui"))]
    let _ = (&mut loaded, started, disk_profile);
    Ok(ExitCode::SUCCESS)
}
