use cxx_qt_lib::{QGuiApplication, QQmlApplicationEngine, QUrl};
use matters_core::calendar::{CalendarSource, FakeCalendarSource};
use matters_core::{Database, SettingsFile};

fn main() {
    // An engine checker's child (#45) stops here, before Qt or anything
    // else starts. Every other start decodes other members' engine bytes
    // through such a child, this binary run again in check mode.
    matters_core::crdt::isolation::run_if_requested();
    matters_core::crdt::isolation::install(std::sync::Arc::new(
        matters_core::crdt::isolation::ChildProcess::this_executable(),
    ));

    // Read before the application starts: the user's explicit style choice.
    let explicit_style = std::env::var_os("QT_QUICK_CONTROLS_STYLE");

    // One instance on the session bus (#203). A start while Matters runs
    // hands over to it, and it shows its window; a D-Bus call while Matters
    // is closed starts it with no window.
    let background = std::env::args().any(|arg| arg == matters_ui::service::SERVICE_FLAG);
    matters_ui::service::set_started_in_background(background);
    let bus = match matters_ui::service::claim(background) {
        matters_ui::service::Claim::Running => return,
        matters_ui::service::Claim::Primary(bus) => bus,
    };

    // Open the user's database before the UI exists. If it cannot be opened,
    // refuse to start rather than run against a store that would not persist.
    let db = match Database::open_default() {
        Ok(db) => db,
        Err(err) => {
            let location = Database::default_path()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|_| "<unknown>".to_string());
            eprintln!("matters: cannot open database at {location}: {err}");
            std::process::exit(1);
        }
    };
    matters_ui::install_database(db.clone());
    // Where the command line's token goes when it is allowed (#200).
    if let Some(path) = matters_automation::cli_token::default_path() {
        matters_ui::install_cli_token_file(path);
    }
    // The automation interface (#203), over the same database.
    if let Some(bus) = &bus {
        if let Err(err) = matters_ui::service::serve_automation(bus, db.clone()) {
            eprintln!("matters: the automation interface is unavailable: {err}");
        }
    }
    // This device's settings (#72). An unreadable file gives the defaults,
    // and the app says so once it is up.
    match SettingsFile::in_config_dir() {
        Ok(file) => matters_ui::install_settings(Some(file), None),
        Err(err) => matters_ui::install_settings(None, Some(err.to_string())),
    }
    // Sync (#42), when the desktop has a keyring for this device's keys.
    // Without one, Matters works as before and Sync says why it can't.
    match matters_keyring::Oo7KeyStore::open() {
        Ok(keys) => {
            let data_dir = Database::default_path()
                .ok()
                .and_then(|p| p.parent().map(std::path::Path::to_path_buf))
                .unwrap_or_else(std::env::temp_dir);
            match matters_sync_app::SyncApp::open(
                std::sync::Arc::new(db),
                std::sync::Arc::new(keys),
                matters_ui::saved_sync_endpoint(),
                data_dir,
                matters_ui::sync_changed_notice,
                matters_ui::save_sync_endpoint,
            ) {
                Ok(app) => matters_ui::install_sync(app),
                Err(err) => eprintln!("matters: sync is unavailable: {err}"),
            }
        }
        Err(err) => eprintln!("matters: sync is unavailable without a keyring: {err}"),
    }
    // Reminders (#60) as desktop notifications.
    matters_ui::install_notifier(Box::new(matters_ui::notify::DesktopNotifier));
    // The desktop's accent colour and contrast preference (#76), followed
    // from the XDG desktop portal on a worker thread.
    matters_ui::appearance::start_portal();
    matters_ui::init_qml();

    // The desktop entry the window belongs to (#73).
    matters_ui::set_desktop_identity();
    let mut app = QGuiApplication::new();
    // After the application (and the desktop's platform theme) has started,
    // before any QML loads.
    matters_ui::apply_app_style(explicit_style.as_deref());
    // The interface in the user's language, when Matters has it (#75).
    matters_ui::i18n::register_catalogs();
    matters_ui::i18n::install_system_translation();
    // Calendar events (#62), read on a worker thread. Without Evolution
    // Data Server there are none, and Preferences says why (in the user's
    // language, so once the translation is in).
    let calendars: Box<dyn CalendarSource> = match matters_ui::eds::EdsSource::load() {
        Ok(source) => Box::new(source),
        Err(reason) => Box::new(FakeCalendarSource::unavailable(reason.0)),
    };
    matters_ui::install_calendar_source(calendars, true);
    let mut engine = QQmlApplicationEngine::new();

    if let Some(engine) = engine.as_mut() {
        engine.load(&QUrl::from("qrc:/qt/qml/matters/qml/Main.qml"));
    }

    if let Some(app) = app.as_mut() {
        app.exec();
    }
    // Held until the app quits: dropping it releases the bus name.
    drop(bus);
}
