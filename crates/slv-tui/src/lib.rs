//! The terminal interface, `slv tui`.

#![forbid(unsafe_code)]

pub mod app;
pub mod forms;
pub mod history;
pub mod logo;
pub mod render;
pub mod support;
pub mod theme;
pub mod widgets;

pub use app::{App, Page};

use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::crossterm::cursor::{Hide, Show};
use ratatui::crossterm::event::{self, Event, KeyEventKind};
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, SetTitle, disable_raw_mode, enable_raw_mode,
};
use slv_core::commons;
use slv_core::input;
use std::io::{IsTerminal, stdout};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use support::mark_pasted_text;

pub fn run() -> anyhow::Result<()> {
    let needs_terminal = || anyhow::anyhow!("`slv tui` needs a terminal");
    let mut out = stdout();
    if !out.is_terminal() {
        return Err(needs_terminal());
    }
    input::check_terminal().map_err(anyhow::Error::msg)?;
    let mut app = App::new();
    enable_raw_mode().map_err(|_| needs_terminal())?;
    execute!(
        out,
        EnterAlternateScreen,
        Hide,
        SetTitle("SLV - Terminal User Interface")
    )?;
    mark_pasted_text(&mut out, true);
    let backend = CrosstermBackend::new(out);
    let mut terminal = Terminal::new(backend)?;

    let running = Arc::new(AtomicBool::new(true));
    let signal_running = Arc::clone(&running);
    let _ = ctrlc::set_handler(move || {
        signal_running.store(false, Ordering::SeqCst);
    });

    let result = run_loop(&mut terminal, &mut app, &running);
    mark_pasted_text(terminal.backend_mut(), false);
    let _ = disable_raw_mode();
    let _ = execute!(terminal.backend_mut(), LeaveAlternateScreen, Show);
    let _ = terminal.show_cursor();
    result.map_err(anyhow::Error::msg)
}

fn run_loop<B: ratatui::backend::Backend + std::io::Write>(
    terminal: &mut Terminal<B>,
    app: &mut App,
    running: &Arc<AtomicBool>,
) -> Result<(), String> {
    loop {
        if !running.load(Ordering::SeqCst) {
            app.should_quit = true;
        }
        app.tick();
        if let Some(pending) = app.pending_command.take() {
            mark_pasted_text(terminal.backend_mut(), false);
            let _ = disable_raw_mode();
            let _ = execute!(terminal.backend_mut(), LeaveAlternateScreen, Show);
            let status = Command::new(commons::program(&pending.program))
                .args(&pending.args)
                .env_clear()
                .envs(pending.envs)
                .stdin(Stdio::inherit())
                .stdout(Stdio::inherit())
                .stderr(Stdio::inherit())
                .status();
            let _ = enable_raw_mode();
            // Everything that was typed until now was for the program.
            let _ = input::forget_keys();
            let _ = execute!(
                terminal.backend_mut(),
                EnterAlternateScreen,
                Hide,
                SetTitle("SLV - Terminal User Interface")
            );
            mark_pasted_text(terminal.backend_mut(), true);
            let _ = terminal.clear();
            let result = match status {
                Ok(s) if s.success() => Ok(()),
                Ok(s) => Err(format!("exit status: {}", s)),
                Err(error) => Err(error.to_string()),
            };
            // Ctrl+C was meant for the program, and there it only arrives as a signal.
            running.store(true, Ordering::SeqCst);
            app.finish_external_command(result);
        }
        terminal
            .draw(|frame| render::draw(frame, app))
            .map_err(|error| error.to_string())?;
        let timeout = if app.show_splash {
            Duration::from_millis(28)
        } else {
            Duration::from_millis(50)
        };
        let on_screen = app.dialog_in_front();
        let mut ready = event::poll(timeout).map_err(|error| error.to_string())?;
        while ready {
            let event = event::read().map_err(|error| error.to_string())?;
            // Nobody can answer a question or close a message that isn't on the screen yet. What still
            // arrives was typed before that, while SLV was busy, or is the rest of a pasted text, from
            // a terminal that doesn't mark it. Only Ctrl+C means the same everywhere.
            let dialog = app.dialog_in_front();
            let is_early = dialog.is_some() && dialog != on_screen;
            match event {
                Event::Key(key) if key.kind != KeyEventKind::Press => {}
                Event::Key(key) if !is_early || app::is_ctrl_c(key) => app.handle_key(key),
                Event::Paste(text) if !is_early => app.paste(&text),
                _ => {}
            }
            if app.should_quit || app.pending_command.is_some() {
                break;
            }
            #[cfg(unix)]
            let more = event::poll(Duration::ZERO);
            #[cfg(not(unix))]
            let more = input::has_more_keys();
            ready = more.map_err(|error| error.to_string())?;
        }
        if app.should_quit {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use slv_core::environments::Environment;
    use slv_core::envproviders::SecretBinding;
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::Path;
    use std::time::Instant;

    fn draw_text(app: &App, width: u16, height: u16) -> String {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| render::draw(f, app)).unwrap();
        let buffer = terminal.backend().buffer();
        let mut out = String::new();
        for y in 0..height {
            let mut skip = false;
            for x in 0..width {
                if skip {
                    skip = false;
                    continue;
                }
                let symbol = buffer.cell((x, y)).map(|cell| cell.symbol()).unwrap_or(" ");
                out.push_str(symbol);
                if unicode_width::UnicodeWidthStr::width(symbol) == 2 {
                    skip = true;
                }
            }
            out.push('\n');
        }
        out
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn the_main_menu_leads_to_every_page() {
        let mut app = App::new_without_splash();
        app.recent.clear();
        let text = draw_text(&app, 120, 40);
        assert!(text.contains("Secure Local Vault"));
        assert!(text.contains("Vaults"));
        assert!(text.contains("Browse, inspect"));
        assert!(text.contains("Profiles"));
        assert!(text.contains("Environments"));
        assert!(text.contains("System"));
        assert!(text.contains("Help"));
        assert!(text.contains("Main Menu"));
        assert!(text.contains("Status"));
        assert!(text.contains("Page:"));
        assert!(text.contains("Made with"));
        app.handle_key(key(KeyCode::Char('p')));
        assert_eq!(app.page, Page::Profiles);
        app.handle_key(key(KeyCode::Esc));
        assert_eq!(app.page, Page::Main);
        app.handle_key(key(KeyCode::Char('q')));
        assert!(app.should_quit);
    }

    #[test]
    fn splash_renders_logo_and_subtitle() {
        let mut app = App::new_without_splash();
        app.show_splash = true;
        app.motion_enabled = false;
        let text = draw_text(&app, 100, 35);
        assert!(text.contains("Secure Local Vault"));
        assert!(text.contains('▓'));
    }

    #[test]
    fn vault_browser_two_pane_and_open_fixture() {
        let fixture_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/vaults");
        let mut app = App::new_without_splash();
        app.cwd = fixture_dir;
        app.navigate(Page::Vaults);
        let text = draw_text(&app, 120, 40);
        assert!(text.contains("Directories"));
        assert!(text.contains("Vault Files"));
        assert!(text.contains("📁 . (current)"));
        assert!(text.contains("ecc.slv.yaml"));
        app.vault_focus = 1;
        let index = app
            .vault_files
            .iter()
            .position(|e| e.name == "ecc.slv.yaml")
            .expect("fixture vault listed");
        app.vault_file_selected = index;
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(app.page, Page::VaultView);
        let text = draw_text(&app, 120, 40);
        assert!(text.contains("Metadata"));
        assert!(text.contains("Access"));
        assert!(text.contains("Items"));
        assert!(text.contains("ecc-vault"));
        assert!(text.contains("Vault Path"));
        assert!(text.contains("plain_text"));
    }

    #[test]
    fn vault_view_tables_and_accessors() {
        let source =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/vaults/ecc.slv.yaml");
        let mut app = App::new_without_splash();
        app.open_vault(source);
        app.handle_key(key(KeyCode::Tab));
        assert_eq!(app.vault_view_focus, 1);
        let text = draw_text(&app, 120, 40);
        assert!(text.contains("Type"));
        assert!(text.contains("Public Key"));
        assert!(text.contains("SLV_EPK_"));
        app.handle_key(key(KeyCode::Tab));
        assert_eq!(app.vault_view_focus, 2);
        let text = draw_text(&app, 120, 40);
        assert!(text.contains("plain_text"));
        assert!(text.contains("Name"));
        assert!(text.contains("Type"));
        assert!(text.contains("Value"));
    }

    #[test]
    fn profiles_and_environment_pages_render_tables() {
        let mut app = App::new_without_splash();
        app.profile_list = vec!["dev".to_string(), "prod".to_string()];
        app.page = Page::Profiles;
        let text = draw_text(&app, 120, 40);
        assert!(text.contains("Profiles"));
        assert!(text.contains("Profile Details"));
        assert!(text.contains("Total Profiles"));
        assert!(text.contains("dev"));
        app.page = Page::Environments;
        app.env_list.clear();
        let text = draw_text(&app, 120, 40);
        assert!(text.contains("Session Environment"));
        assert!(text.contains("Self Environment"));
        assert!(text.contains("Browse Environments"));
        assert!(text.contains("Search:"));
        assert!(text.contains("Results"));
    }

    #[test]
    fn modal_add_secret_renders_form_and_cancel() {
        let source =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/vaults/ecc.slv.yaml");
        let mut app = App::new_without_splash();
        app.open_vault(source);
        app.vault_view_focus = 2;
        app.handle_key(key(KeyCode::Char('a')));
        assert!(matches!(app.overlay, Some(app::Overlay::Form(_))));
        let text = draw_text(&app, 120, 40);
        assert!(text.contains("Add New Item"));
        assert!(text.contains("Name *"));
        assert!(text.contains("Encrypted"));
        app.handle_key(key(KeyCode::Esc));
        assert!(app.overlay.is_none());
    }

    #[test]
    fn vault_edit_updates_metadata_in_isolated_temp_copy() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-tmp")
            .join(format!("tui-vault-edit-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let source =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/vaults/ecc.slv.yaml");
        let target = dir.join("ecc.slv.yaml");
        fs::copy(&source, &target).unwrap();
        let mut app = App::new_without_splash();
        app.open_vault(target.clone());
        app.page = Page::VaultEdit;
        app.vault_form = Some(app::VaultFormState {
            editing: true,
            path: target.to_string_lossy().to_string(),
            dir: dir.clone(),
            name: "ecc-vault".to_string(),
            file_name: "ecc.slv.yaml".to_string(),
            namespace: String::new(),
            config_field: 0,
            option_field: 0,
            hash: false,
            pq: true,
            access_query: String::new(),
            search_results: Vec::new(),
            granted: vec![slv_core::environments::Environment {
                public_key: "SLV_EPK_TEST".to_string(),
                name: "dummy".to_string(),
                email: String::new(),
                env_type: slv_core::environments::SERVICE.to_string(),
                tags: Vec::new(),
                binding: String::new(),
            }],
            share_with_self: false,
            share_with_k8s: false,
            k8s_env: None,
            has_offered_root: false,
            focus: 0,
            search_selected: 0,
            granted_selected: 0,
            unlocked: false,
        });
        for _ in 0..9 {
            app.handle_key(key(KeyCode::Backspace));
        }
        for ch in "renamed-vault".chars() {
            app.handle_key(key(KeyCode::Char(ch)));
        }
        app.submit_vault_form();
        let vault = slv_core::vaults::Vault::open(target.to_str().unwrap()).unwrap();
        assert_eq!(vault.name(), "renamed-vault");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn new_environment_wizard_creates_direct_environment() {
        let mut app = App::new_without_splash();
        app.page = Page::NewEnvironment;
        // Select Direct provider (second item)
        app.handle_key(key(KeyCode::Down));
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(app.env_wizard.step, 1);
        for ch in "svc-test".chars() {
            app.handle_key(key(KeyCode::Char(ch)));
        }
        app.handle_key(key(KeyCode::Tab));
        app.handle_key(key(KeyCode::Tab));
        app.handle_key(key(KeyCode::Tab));
        app.handle_key(key(KeyCode::Tab));
        assert_eq!(app.env_wizard.metadata_focus, 4);
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(app.env_wizard.step, 3);
        // Move to Create button and activate.
        app.handle_key(key(KeyCode::Tab));
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(app.env_wizard.step, 4);
        assert!(app.env_wizard.created.is_some());
        assert!(!app.env_wizard.result_focus_buttons);
        app.handle_key(key(KeyCode::Tab));
        assert!(app.env_wizard.result_focus_buttons);
    }

    #[test]
    fn every_palette_has_its_own_colors() {
        let default = theme::Palette::default();
        assert_eq!(default.accent, ratatui::style::Color::Rgb(0x9d, 0x3a, 0x4f));
        assert_eq!(default.focus, ratatui::style::Color::Rgb(0xc9, 0x6a, 0x82));
        let no_color = theme::Palette::no_color();
        assert_eq!(no_color.accent, ratatui::style::Color::Indexed(255));
        assert_eq!(no_color.border, ratatui::style::Color::Indexed(244));
        let high = theme::Palette::high_contrast();
        assert_eq!(
            high.accent_bright,
            ratatui::style::Color::Rgb(0xff, 0x7a, 0x96)
        );
        assert_eq!(high.warning, ratatui::style::Color::Indexed(226));
    }

    #[test]
    fn recent_round_trip_and_limit() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-tmp")
            .join(format!("tui-recent-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let first = dir.join("first.slv.yaml");
        let second = dir.join("second.slv.yaml");
        fs::write(&first, "x").unwrap();
        fs::write(&second, "y").unwrap();
        let place = |file| commons::simple_path(fs::canonicalize(file).unwrap());
        let (first, second) = (place(&first), place(&second));
        let recent_file = dir.join("tui-recent.json");
        support::recent::add_to(&recent_file, first.to_str().unwrap());
        support::recent::add_to(&recent_file, second.to_str().unwrap());
        support::recent::add_to(&recent_file, first.to_str().unwrap());
        let loaded = support::recent::load_from(&recent_file);
        assert_eq!(
            loaded,
            vec![
                first.to_string_lossy().to_string(),
                second.to_string_lossy().to_string()
            ]
        );
        let _ = fs::remove_file(&second);
        assert_eq!(
            support::recent::load_from(&recent_file),
            vec![first.to_string_lossy().to_string()]
        );
        // On Windows, this is the way in which older versions have written it.
        let list = serde_json::json!({ "recent": [fs::canonicalize(&first).unwrap(), first] });
        fs::write(&recent_file, list.to_string()).unwrap();
        assert_eq!(
            support::recent::load_from(&recent_file),
            vec![first.to_string_lossy().to_string()]
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn details_and_confirm_modals_match_focus_layout() {
        let source =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/vaults/ecc.slv.yaml");
        let mut app = App::new_without_splash();
        app.open_vault(source);
        app.vault_view_focus = 2;
        app.vault_items_have_selection = true;
        app.vault_item_selected = 3;
        app.handle_key(key(KeyCode::Enter));
        let text = draw_text(&app, 120, 40);
        assert!(text.contains("Item Details"));
        assert!(text.contains("Name: plain_text"));
        assert!(text.contains("hello plaintext"));
        app.handle_key(key(KeyCode::Esc));
        assert!(app.overlay.is_none());
        app.vault_item_selected = 1;
        app.handle_key(key(KeyCode::Char('d')));
        let text = draw_text(&app, 120, 40);
        assert!(text.contains("Confirm Destructive Action"));
        assert!(text.contains("item 'api_key'?"));
        assert!(text.contains("Cancel"));
        assert!(text.contains("Delete"));
    }

    #[test]
    fn password_provider_wizard_shows_policy_and_review() {
        let mut app = App::new_without_splash();
        app.page = Page::NewEnvironment;
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(app.env_wizard.provider, "password");
        for ch in "svc-user".chars() {
            app.handle_key(key(KeyCode::Char(ch)));
        }
        for _ in 0..4 {
            app.handle_key(key(KeyCode::Tab));
        }
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(app.env_wizard.step, 2);
        let text = draw_text(&app, 120, 40);
        assert!(text.contains("Configure Password Provider"));
        assert!(text.contains("password *"));
        assert!(text.contains("Password Policy"));
        assert!(text.contains("Confirm Password *"));
        app.handle_key(key(KeyCode::Esc));
        assert_eq!(app.env_wizard.step, 1);
    }

    #[test]
    fn vault_edit_page_renders_sections_and_submit() {
        let mut app = App::new_without_splash();
        let fixture_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/vaults");
        app.cwd = fixture_dir;
        app.navigate(Page::Vaults);
        app.vault_focus = 1;
        let idx = app
            .vault_files
            .iter()
            .position(|e| e.name == "ecc.slv.yaml")
            .unwrap();
        app.vault_file_selected = idx;
        app.handle_key(key(KeyCode::Enter));
        app.handle_key(key(KeyCode::Char('e')));
        assert_eq!(app.page, Page::VaultEdit);
        let text = draw_text(&app, 120, 40);
        assert!(text.contains("Vault Configuration"));
        assert!(text.contains("Options (Read-Only)"));
        assert!(text.contains("Quick Access (Locked - No Access)"));
        assert!(text.contains("Edit Vault"));
        app.handle_key(key(KeyCode::Tab));
        assert_eq!(app.vault_form.as_ref().unwrap().focus, 7);
    }

    fn fixture_environment(key: &str) -> slv_core::environments::Environment {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/environments/environments.json");
        let value: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
        let def = value[key]["def"].as_str().unwrap();
        slv_core::environments::Environment::from_def_str(def).unwrap()
    }

    #[test]
    fn environment_details_hide_search_and_support_inline_edit() {
        let env = fixture_environment("user_ecc");
        let mut app = App::new_without_splash();
        app.page = Page::Environments;
        app.env_list = vec![env.clone()];
        app.env_view = app::EnvView::Details(env);
        app.env_focus = app::EnvFocus::Details;
        let text = draw_text(&app, 120, 40);
        assert!(text.contains("Environment: alice"));
        assert!(text.contains("Name:"));
        assert!(text.contains("Public Key:"));
        assert!(text.contains("EDS:"));
        assert!(!text.contains("Search:"));
        app.handle_key(key(KeyCode::Enter));
        let edit = app.env_edit.as_ref().expect("inline edit form");
        assert_eq!(edit.field, "Name");
        assert_eq!(edit.value, "alice");
        let text = draw_text(&app, 120, 40);
        assert!(text.contains("Edit Name"));
        assert!(text.contains("Push to Profile"));
        assert!(text.contains("Save Locally"));
        app.handle_key(key(KeyCode::Char('X')));
        app.handle_key(key(KeyCode::Tab));
        app.handle_key(key(KeyCode::Tab));
        app.handle_key(key(KeyCode::Tab));
        app.handle_key(key(KeyCode::Enter));
        assert!(app.env_edit.is_none());
        assert!(
            app.message
                .contains("Applied temporary local change to Name")
        );
        let text = draw_text(&app, 120, 40);
        assert!(text.contains("aliceX"));
    }

    #[test]
    fn global_shortcuts_are_suppressed_while_typing() {
        let mut app = App::new_without_splash();
        app.page = Page::NewEnvironment;
        app.env_wizard.step = 1;
        app.env_wizard.metadata_focus = 0;
        app.handle_key(key(KeyCode::Char('1')));
        assert_eq!(app.page, Page::NewEnvironment);
        assert_eq!(app.env_wizard.name, "1");

        let mut app = App::new_without_splash();
        app.page = Page::Environments;
        app.env_view = app::EnvView::List;
        app.env_focus = app::EnvFocus::Search;
        app.handle_key(key(KeyCode::Char('2')));
        app.handle_key(key(KeyCode::Char('?')));
        assert_eq!(app.page, Page::Environments);
        assert_eq!(app.env_query, "2?");
    }

    #[test]
    fn environment_eds_search_parses_and_reports_invalid_input() {
        let env = fixture_environment("user_ecc");
        let eds = env.to_def_str(false).unwrap();
        let mut app = App::new_without_splash();
        app.page = Page::Environments;
        app.env_view = app::EnvView::List;
        app.env_focus = app::EnvFocus::Search;
        for ch in eds.chars() {
            app.handle_key(key(KeyCode::Char(ch)));
        }
        assert!(matches!(app.env_view, app::EnvView::Eds(_)));
        assert_eq!(app.env_focus, app::EnvFocus::Details);
        let text = draw_text(&app, 120, 40);
        assert!(text.contains("Environment from EDS"));
        assert!(text.contains("Name:"));
        assert!(text.contains("alice"));

        let mut app = App::new_without_splash();
        app.page = Page::Environments;
        app.env_view = app::EnvView::List;
        app.env_focus = app::EnvFocus::Search;
        for ch in "SLV_EDS_ABC".chars() {
            app.handle_key(key(KeyCode::Char(ch)));
        }
        assert!(matches!(app.env_view, app::EnvView::List));
        let text = draw_text(&app, 120, 40);
        assert!(text.contains("Invalid EDS"));
        assert!(text.contains("panic during EDS parsing"));
    }

    #[test]
    fn ctrl_c_always_quits() {
        let mut app = App::new_without_splash();
        for open in [
            |_: &mut App| {},
            |app: &mut App| app.show_info("something"),
            |app: &mut App| {
                app.navigate(Page::Vaults);
                app.vault_focus = 1;
                app.handle_key(key(KeyCode::Char('/')));
                assert!(matches!(app.overlay, Some(app::Overlay::Form(_))));
            },
            |app: &mut App| app.navigate(Page::VaultNew),
            |app: &mut App| app.show_splash = true,
        ] {
            open(&mut app);
            assert!(!app.should_quit);
            app.handle_key(ctrl('c'));
            assert!(app.should_quit);
            app.should_quit = false;
        }
    }

    #[test]
    fn every_letter_can_be_part_of_a_name() {
        let mut app = App::new_without_splash();
        app.navigate(Page::VaultNew);
        for ch in "kafka-jobs q?1".chars() {
            app.handle_key(key(KeyCode::Char(ch)));
        }
        let form = app.vault_form.as_ref().unwrap();
        assert_eq!(form.name, "kafka-jobs q?1");
        assert_eq!(form.file_name, "kafka-jobs q?1.slv.yaml");
    }

    #[test]
    fn vault_form_search_placeholder_and_granted_access() {
        let mut app = App::new_without_splash();
        app.navigate(Page::VaultNew);
        if let Some(form) = app.vault_form.as_mut() {
            form.access_query = "foo".to_string();
        }
        app.update_vault_search_results();
        let row = &app.vault_form.as_ref().unwrap().search_results[0];
        assert_eq!(row.label, "No active profile");
        assert_eq!(
            row.secondary,
            "Enter an SLV public key directly and press Enter"
        );
        let text = draw_text(&app, 120, 40);
        assert!(text.contains("No active profile"));
        assert_eq!(app.vault_form.as_ref().unwrap().granted.len(), 0);
        app.handle_key(key(KeyCode::Tab));
        app.handle_key(key(KeyCode::Tab));
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(app.vault_form.as_ref().unwrap().granted.len(), 0);

        let env = fixture_environment("service_pq");
        app.add_granted_env(env.clone());
        assert_eq!(app.vault_form.as_ref().unwrap().granted.len(), 1);
        let text = draw_text(&app, 120, 40);
        assert!(text.contains("service-pq"));
        app.remove_granted_env(&env.public_key);
        assert_eq!(app.vault_form.as_ref().unwrap().granted.len(), 0);
    }

    const SECRET: &str = "correct-horse-battery";
    const OTHER_SECRET: &str = "another-long-secret";

    /// The items of an unlocked vault: two secrets and one that isn't encrypted.
    fn app_with_secrets(test: &str) -> (App, std::path::PathBuf, slv_core::crypto::SecretKey) {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-tmp")
            .join(format!("tui-{test}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let (env, key) = slv_core::environments::Environment::new(
            "reader",
            slv_core::environments::SERVICE,
            false,
        )
        .unwrap();
        let file = dir.join("app.slv.yaml");
        let path = file.to_str().unwrap();
        let reader = slv_core::crypto::PublicKey::from_string(&env.public_key).unwrap();
        let mut vault =
            slv_core::vaults::Vault::new(path, "app", "", false, false, &[reader]).unwrap();
        vault.put("db_password", SECRET.as_bytes(), true).unwrap();
        vault
            .put("db_token", OTHER_SECRET.as_bytes(), true)
            .unwrap();
        vault.put("region", b"eu-central-1", false).unwrap();
        vault.unlock(&key).unwrap();
        let mut app = App::new_without_splash();
        app.open_vault_instance(vault, path, "opened");
        app.overlay = None;
        app.vault_view_focus = 2;
        app.vault_items_have_selection = true;
        (app, dir, key)
    }

    fn stored_value(dir: &Path, key: &slv_core::crypto::SecretKey, name: &str) -> String {
        let path = dir.join("app.slv.yaml");
        let mut vault = slv_core::vaults::Vault::open(path.to_str().unwrap()).unwrap();
        vault.unlock(key).unwrap();
        vault.get(name).unwrap().value_string().unwrap()
    }

    fn ctrl(ch: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL)
    }

    /// The same letters without Ctrl do something, and `d` even deletes.
    #[test]
    fn letters_with_ctrl_do_nothing_outside_of_forms() {
        let (mut app, dir, _) = app_with_secrets("ctrl");
        let pages = [
            Page::Main,
            Page::Vaults,
            Page::VaultView,
            Page::VaultHistory,
            Page::VaultCommit,
            Page::Profiles,
            Page::Environments,
            Page::System,
            Page::Help,
        ];
        app.cwd = dir.clone();
        app.refresh_vault_browser();
        app.vault_focus = 1;
        for page in pages {
            app.page = page;
            let before = draw_text(&app, 120, 40);
            for ch in "abdehlmnpqrstvx/?123456NEDR".chars() {
                app.handle_key(ctrl(ch));
                assert!(app.page == page && app.overlay.is_none(), "{page:?} {ch}");
            }
            assert_eq!(draw_text(&app, 120, 40), before, "{page:?}");
        }
        assert!(!app.should_quit);
        app.page = Page::VaultView;
        app.handle_key(key(KeyCode::Char('d')));
        assert!(
            app.overlay.is_some(),
            "without Ctrl, it asks before it deletes"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn letters_with_ctrl_are_no_part_of_a_name() {
        let mut app = App::new_without_splash();
        app.navigate(Page::VaultNew);
        app.handle_key(key(KeyCode::Char('a')));
        for ch in "wudk".chars() {
            app.handle_key(ctrl(ch));
        }
        app.type_text("pp\n-1");
        let form = app.vault_form.as_ref().unwrap();
        assert_eq!((&*form.name, &*form.file_name), ("app-1", "app-1.slv.yaml"));
        // On the options, a space would change something.
        app.handle_key(key(KeyCode::Tab));
        app.type_text(" ");
        let form = app.vault_form.as_ref().unwrap();
        assert!((form.focus, form.hash, form.pq) == (1, false, true));

        app.navigate(Page::NewEnvironment);
        app.handle_key(key(KeyCode::Down));
        app.handle_key(key(KeyCode::Enter));
        app.handle_key(ctrl('w'));
        app.type_text("ci");
        assert_eq!(app.env_wizard.name, "ci");
        app.handle_key(ctrl('s'));
        assert_eq!(app.env_wizard.step, 3, "Ctrl+S goes on");
    }

    /// As single keys, a tab moves on to the next field, and a line break after it switches something
    /// there. For a new secret, that's the encryption.
    #[test]
    fn a_pasted_text_stays_in_its_field() {
        let (mut app, dir, secret_key) = app_with_secrets("paste");
        app.handle_key(key(KeyCode::Char('a')));
        app.handle_key(key(KeyCode::BackTab));
        app.paste("logins\r");
        app.handle_key(key(KeyCode::Tab));
        app.paste("alice\tpass word\r\r\rbob\t1\r\n2\n");
        app.handle_key(ctrl('s'));
        let stored = stored_value(&dir, &secret_key, "logins");
        assert_eq!(stored, "alice\tpass word\n\n\nbob\t1\n2\n");
        let file = fs::read_to_string(dir.join("app.slv.yaml")).unwrap();
        assert!(!file.contains("alice"), "it isn't encrypted: {file}");

        // Without a field, nothing happens. The key `d` would ask whether to delete something.
        assert!(app.overlay.is_none());
        app.paste("d");
        assert!(app.overlay.is_none());

        app.navigate(Page::Environments);
        app.env_focus = app::EnvFocus::Search;
        app.paste("ci\r");
        assert_eq!(app.env_query, "ci");
        let _ = fs::remove_dir_all(&dir);
    }

    fn press(app: &mut App, codes: &[KeyCode]) {
        for code in codes {
            app.handle_key(key(*code));
        }
    }

    fn is_asking(app: &App) -> bool {
        matches!(app.overlay, Some(app::Overlay::Confirm(_)))
    }

    #[test]
    fn a_new_value_is_only_readable_if_somebody_agrees() {
        let (mut app, dir, secret_key) = app_with_secrets("agree");
        let file = || fs::read_to_string(dir.join("app.slv.yaml")).unwrap();
        press(&mut app, &[KeyCode::Char('a')]);
        app.paste("alice");
        press(&mut app, &[KeyCode::BackTab]);
        app.paste("login");
        // This takes away the mark for the encryption.
        press(&mut app, &[KeyCode::Tab, KeyCode::Tab, KeyCode::Char(' ')]);
        app.handle_key(ctrl('s'));
        let question = draw_text(&app, 120, 40);
        assert!(question.contains("Save without encryption?"), "{question}");
        assert!(question.contains("the value of 'login'"), "{question}");
        // Whatever isn't a yes leads back to the form, and nothing is lost.
        for no in [KeyCode::Enter, KeyCode::Esc, KeyCode::Char('n')] {
            assert!(is_asking(&app) && !file().contains("login"), "{no:?}");
            press(&mut app, &[no]);
            assert!(matches!(app.overlay, Some(app::Overlay::Form(_))), "{no:?}");
            app.handle_key(ctrl('s'));
        }
        // There, the mark is one key away.
        press(&mut app, &[KeyCode::Esc, KeyCode::Char(' ')]);
        app.handle_key(ctrl('s'));
        assert!(app.overlay.is_none() && !file().contains("alice"));
        assert_eq!(stored_value(&dir, &secret_key, "login"), "alice");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_secret_only_becomes_readable_if_somebody_agrees() {
        let (mut app, dir, _) = app_with_secrets("give-away");
        let file = || fs::read_to_string(dir.join("app.slv.yaml")).unwrap();
        // Everybody knows this value already, so there is nothing to ask.
        app.vault_item_selected = 3;
        press(&mut app, &[KeyCode::Char('e'), KeyCode::Char('b')]);
        app.handle_key(ctrl('s'));
        assert!(app.overlay.is_none() && file().contains("region: eu-central-1b"));

        let (mut app, dir, _) = app_with_secrets("give-away");
        app.vault_item_selected = 1;
        press(
            &mut app,
            &[KeyCode::Char('e'), KeyCode::Tab, KeyCode::Char(' ')],
        );
        app.handle_key(ctrl('s'));
        assert!(is_asking(&app) && !file().contains(SECRET));
        press(&mut app, &[KeyCode::Char('y')]);
        assert!(app.overlay.is_none() && file().contains(SECRET));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_new_environment_can_be_made_from_every_table() {
        for focus in [
            app::EnvFocus::Session,
            app::EnvFocus::SelfEnv,
            app::EnvFocus::Results,
        ] {
            let mut app = App::new_without_splash();
            app.navigate(Page::Environments);
            app.env_focus = focus;
            assert!(draw_text(&app, 120, 40).contains("a: New"));
            app.handle_key(key(KeyCode::Char('a')));
            assert_eq!(app.page, Page::NewEnvironment);
        }
    }

    /// Windows reports AltGr as Ctrl and Alt, and many keyboards need it for `@`.
    #[test]
    fn characters_can_be_typed_with_alt_gr() {
        let alt_gr = KeyModifiers::CONTROL | KeyModifiers::ALT;
        let mut app = App::new_without_splash();
        app.navigate(Page::Environments);
        app.env_focus = app::EnvFocus::Search;
        app.handle_key(KeyEvent::new(KeyCode::Char('@'), alt_gr));
        assert_eq!(app.env_query, "@");
        app.navigate(Page::NewEnvironment);
        app.handle_key(key(KeyCode::Down));
        app.handle_key(key(KeyCode::Enter));
        app.handle_key(KeyEvent::new(KeyCode::Char('@'), alt_gr));
        assert!(draw_text(&app, 120, 40).contains('@'));
    }

    #[test]
    fn secrets_stay_concealed_until_somebody_asks() {
        let (mut app, dir, _) = app_with_secrets("conceal");
        let shows = |app: &App, text: &str| draw_text(app, 120, 40).contains(text);
        assert!(shows(&app, "db_password"));
        assert!(shows(&app, app::CONCEALED));
        assert!(shows(&app, "eu-central-1"), "this one isn't a secret");
        assert!(!shows(&app, SECRET));
        assert!(!shows(&app, OTHER_SECRET));

        app.handle_key(key(KeyCode::Char('x')));
        assert!(shows(&app, SECRET));
        assert!(!shows(&app, OTHER_SECRET), "only the selected one");
        app.handle_key(key(KeyCode::Char('c')));
        assert!(shows(&app, SECRET), "copying leaves it as it is");
        app.handle_key(key(KeyCode::Char('x')));
        assert!(!shows(&app, SECRET));

        for leaves in [KeyCode::Down, KeyCode::Char('m'), KeyCode::Char('?')] {
            app.vault_item_selected = 1;
            app.handle_key(key(KeyCode::Char('x')));
            assert!(shows(&app, SECRET));
            app.handle_key(key(leaves));
            assert!(!shows(&app, SECRET), "{leaves:?} moves on");
            app.handle_key(key(KeyCode::Esc));
            assert!(!shows(&app, SECRET), "it doesn't come back");
            app.page = Page::VaultView;
        }

        app.vault_item_selected = 1;
        app.handle_key(key(KeyCode::Char('x')));
        app.tick();
        assert!(shows(&app, SECRET));
        app.revealed_at = Instant::now().checked_sub(app::REVEAL_TIME + Duration::from_secs(1));
        app.tick();
        assert!(!shows(&app, SECRET), "it hides by itself");

        app.handle_key(key(KeyCode::Char('l')));
        assert!(shows(&app, "[LOCKED]"));
        app.handle_key(key(KeyCode::Char('x')));
        assert!(shows(&app, "Cannot show a secret"));
        assert!(!shows(&app, SECRET));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn dialogs_conceal_secrets_too() {
        let (mut app, dir, _) = app_with_secrets("dialogs");
        let shows = |app: &App, text: &str| draw_text(app, 120, 40).contains(text);
        app.handle_key(key(KeyCode::Enter));
        assert!(shows(&app, "Item Details"));
        assert!(shows(&app, "x Show"));
        assert!(!shows(&app, SECRET));
        app.handle_key(key(KeyCode::Char('x')));
        assert!(shows(&app, SECRET));
        assert!(shows(&app, "x Hide"));
        app.handle_key(key(KeyCode::Esc));
        assert!(!shows(&app, SECRET));

        for format in ["json", "yaml", "env"] {
            app.show_form(app::FormModal::new(
                app::FormKind::ExportVault,
                "Export",
                vec![
                    app::FormField::text("Format", format),
                    app::FormField::checkbox("Base64", false),
                    app::FormField::checkbox("Metadata", false),
                ],
            ));
            app.submit_form();
            assert!(shows(&app, app::CONCEALED), "{format}");
            assert!(shows(&app, "eu-central-1"), "{format}");
            assert!(!shows(&app, SECRET), "{format}");
            app.handle_key(key(KeyCode::Char('x')));
            assert!(shows(&app, SECRET), "{format}");
            assert!(shows(&app, OTHER_SECRET), "{format}");
            app.handle_key(key(KeyCode::Esc));
        }

        let file = dir.join("config.txt");
        fs::write(&file, "password = {{SLV.app.db_password}}").unwrap();
        app.show_form(app::FormModal::new(
            app::FormKind::DerefFile,
            "Dereference",
            vec![
                app::FormField::text("File", file.to_str().unwrap()),
                app::FormField::checkbox("Preview", true),
            ],
        ));
        app.submit_form();
        for _ in 0..30 {
            app.handle_key(key(KeyCode::Down));
        }
        assert!(shows(&app, "password = {{SLV.app.db_password}}"));
        app.handle_key(key(KeyCode::Char('x')));
        assert!(shows(&app, &format!("password = {SECRET}")));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn editing_does_not_bring_up_a_secret_by_itself() {
        let (mut app, dir, secret_key) = app_with_secrets("edit");
        let shows = |app: &App, text: &str| draw_text(app, 120, 40).contains(text);
        app.handle_key(key(KeyCode::Char('e')));
        assert!(shows(&app, "Edit Item"));
        assert!(shows(&app, "Type a new value"));
        assert!(!shows(&app, SECRET));
        app.handle_key(ctrl('s'));
        assert!(app.overlay.is_none());
        assert_eq!(stored_value(&dir, &secret_key, "db_password"), SECRET);

        app.handle_key(key(KeyCode::Char('e')));
        app.handle_key(ctrl('x'));
        assert!(shows(&app, SECRET), "now it was asked for");
        app.handle_key(key(KeyCode::Char('!')));
        app.handle_key(ctrl('x'));
        assert!(!shows(&app, SECRET));
        app.handle_key(ctrl('s'));
        let changed = format!("{SECRET}!");
        assert_eq!(stored_value(&dir, &secret_key, "db_password"), changed);

        // The file was read again, and nobody else unlocks it here.
        if let Some((_, vault, _)) = app.vault.as_mut() {
            vault.unlock(&secret_key).unwrap();
        }
        app.handle_key(key(KeyCode::Char('e')));
        for ch in "zebra".chars() {
            app.handle_key(key(KeyCode::Char(ch)));
        }
        assert!(!shows(&app, "zebra"));
        assert!(shows(&app, "•••••"));
        app.handle_key(ctrl('s'));
        assert_eq!(stored_value(&dir, &secret_key, "db_password"), "zebra");

        // Somebody who types a value that won't be encrypted may read along.
        app.handle_key(key(KeyCode::Char('a')));
        for ch in "zebra".chars() {
            app.handle_key(key(KeyCode::Char(ch)));
        }
        assert!(!shows(&app, "zebra"));
        app.handle_key(key(KeyCode::Tab));
        app.handle_key(key(KeyCode::Char(' ')));
        assert!(shows(&app, "zebra"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn keys_of_environments_stay_concealed_until_somebody_asks() {
        let shows = |app: &App, text: &str| draw_text(app, 120, 40).contains(text);
        let (mut env, secret_key) = Environment::new("reader", "user", false).unwrap();
        let mut app = App::new_without_splash();
        app.page = Page::NewEnvironment;
        app.env_wizard.step = 4;
        app.env_wizard.created = Some(env.clone());
        app.env_wizard.secret_key = Some(secret_key.to_slv_string());
        assert!(shows(&app, "Secret Key"));
        assert!(!shows(&app, "SLV_ESK_"));
        app.handle_key(key(KeyCode::Char('x')));
        assert!(shows(&app, "SLV_ESK_"));

        let mut app = App::new_without_splash();
        app.page = Page::Environments;
        app.env_focus = app::EnvFocus::Details;
        app.env_view = app::EnvView::Details(env.clone());
        assert!(shows(&app, "SLV_EDS_") && !shows(&app, "Secret Binding"));
        let binding = |provider: &str| {
            let binding = SecretBinding {
                provider: provider.to_string(),
                reference: BTreeMap::from([("ssk".to_string(), b"x".to_vec())]),
            };
            binding.to_slv_string().unwrap()
        };
        let binding_of_definition = |env: &Environment| {
            let rows = App::env_detail_fields(env);
            let definition = &rows.iter().find(|(label, _)| *label == "EDS").unwrap().1;
            Environment::from_def_str(definition).unwrap().binding
        };

        // Anybody could try passwords, so that binding is never part of the definition.
        env.binding = binding("password");
        app.env_view = app::EnvView::Details(env.clone());
        assert_eq!(binding_of_definition(&env), "");
        assert!(shows(&app, "SLV_EDS_") && shows(&app, "Secret Binding"));
        assert!(!shows(&app, "SLV_ESB_"));
        app.handle_key(key(KeyCode::Char('x')));
        assert!(shows(&app, "SLV_ESB_"));
        let text = app::format_env_details(&env, false);
        assert!(text.contains("SLV_EDS_") && !text.contains("SLV_ESB_"));
        assert!(app::format_env_details(&env, true).contains(&env.binding));

        // Everybody who may use the key of a service can also have the binding to it.
        env.binding = binding("aws");
        assert_eq!(binding_of_definition(&env), env.binding);
        let text = app::format_env_details(&env, false);
        assert!(!text.contains("SLV_ESB_") && !text.contains("SLV_EDS_"));
    }

    /// Names can come from anybody, and must not control the terminal.
    #[test]
    fn escape_sequences_in_a_name_do_nothing() {
        let mut env = Environment::new("x", "user", false).unwrap().0;
        env.name = "ev\u{1b}[31mil\u{202e}\u{7}!".to_string();
        let mut app = App::new_without_splash();
        app.page = Page::Environments;
        app.env_view = app::EnvView::Details(env.clone());
        for _ in 0..2 {
            let text = draw_text(&app, 120, 40);
            assert!(text.contains("ev[31mil!"), "{text}");
            let is_unsafe = |ch: char| ch != '\n' && ch.is_control() || ch == '\u{202e}';
            assert!(!text.contains(is_unsafe));
            app.show_info(env.name.clone());
        }
    }

    #[test]
    fn notices_are_shown_one_after_another() {
        let mut app = App::new_without_splash();
        slv_core::notices::add("first notice");
        slv_core::notices::add("second notice");
        for notice in ["first notice", "second notice"] {
            app.tick();
            app.tick();
            assert!(draw_text(&app, 120, 40).contains(notice));
            app.handle_key(key(KeyCode::Esc));
        }
        app.tick();
        assert!(app.overlay.is_none());
    }

    #[test]
    fn text_modal_and_action_menu_keyboard_navigation() {
        let mut app = App::new_without_splash();
        app.show_text("Info", "body", true);
        app.handle_key(key(KeyCode::Tab));
        match &app.overlay {
            Some(app::Overlay::Text(modal)) => assert!(modal.focus_close),
            other => panic!("unexpected overlay: {}", other.is_some()),
        }
        app.handle_key(key(KeyCode::Enter));
        assert!(app.overlay.is_none());

        let items = (0..3)
            .map(|idx| app::ActionItem {
                label: format!("Item {idx}"),
                description: String::new(),
                danger: false,
                action: Box::new(|_| {}),
            })
            .collect();
        app.show_action_menu("Menu", items);
        app.handle_key(key(KeyCode::Up));
        match &app.overlay {
            Some(app::Overlay::ActionMenu(menu)) => assert_eq!(menu.selected, 2),
            _ => panic!("action menu missing"),
        }
        app.handle_key(key(KeyCode::Down));
        match &app.overlay {
            Some(app::Overlay::ActionMenu(menu)) => assert_eq!(menu.selected, 0),
            _ => panic!("action menu missing"),
        }
    }
}
