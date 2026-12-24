//! The words MonoHub shows without its window: the tray menu and tooltip, the notifications and the titles
//! of the file dialogs. The interface's own messages are in app/src/lib/i18n; these live here because the
//! tray exists while the window does not (MonoHub keeps running in the tray after the window is closed, and
//! can start hidden), so it cannot ask the window for them. The window tells which language it shows
//! (`app_set_language`), and the answer is kept in the settings file for the next start.
//!
//! Message templates have {name} placeholders, filled by [`fill`].

use std::sync::Mutex;

use tauri::{AppHandle, Manager};

use crate::AppState;

/// A language of the interface (the same codes as app/src/lib/i18n/languages.ts).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Language {
    #[default]
    En,
    De,
    Es,
    Fr,
    It,
    Pl,
    PtBr,
    Tr,
    Zh,
}

impl Language {
    #[cfg(test)]
    pub const ALL: [Language; 9] = [
        Language::En,
        Language::De,
        Language::Es,
        Language::Fr,
        Language::It,
        Language::Pl,
        Language::PtBr,
        Language::Tr,
        Language::Zh,
    ];

    /// The language with this code, if MonoHub has it.
    pub fn from_code(code: &str) -> Option<Language> {
        Some(match code.to_ascii_lowercase().replace('_', "-").as_str() {
            "en" => Language::En,
            "de" => Language::De,
            "es" => Language::Es,
            "fr" => Language::Fr,
            "it" => Language::It,
            "pl" => Language::Pl,
            "pt-br" => Language::PtBr,
            "tr" => Language::Tr,
            "zh" => Language::Zh,
            _ => return None,
        })
    }

    pub fn code(self) -> &'static str {
        match self {
            Language::En => "en",
            Language::De => "de",
            Language::Es => "es",
            Language::Fr => "fr",
            Language::It => "it",
            Language::Pl => "pl",
            Language::PtBr => "pt-br",
            Language::Tr => "tr",
            Language::Zh => "zh",
        }
    }
}

/// Every text of the tray and the notifications, in one language.
#[derive(Debug)]
pub struct Words {
    pub open: &'static str,
    /// {version}
    pub update_to: &'static str,
    /// {version}
    pub tooltip_update: &'static str,
    pub stop_macros: &'static str,
    pub experimental_off: &'static str,
    pub read_only: &'static str,
    pub quit: &'static str,
    /// {n}
    pub profile: &'static str,
    /// {n}, {dpi}
    pub dpi_level: &'static str,
    /// After a device's battery in the tray: "(charging)".
    pub charging: &'static str,
    /// "(full)".
    pub full: &'static str,
    pub still_title: &'static str,
    pub still_body: &'static str,
    /// {name}
    pub low_title: &'static str,
    /// {percent}
    pub low_body: &'static str,
    /// {name}
    pub full_title: &'static str,
    pub full_body: &'static str,
    /// {version}
    pub update_title: &'static str,
    /// A new version this copy installs itself (Windows).
    pub update_body: &'static str,
    /// A new version this copy can only be told about (the Linux copies of updates.rs).
    pub update_notice_body: &'static str,
    pub export_macro: &'static str,
    pub import_macro: &'static str,
    pub save_report: &'static str,
    /// Another process kept the devices: MonoHub ends.
    pub busy_title: &'static str,
    pub busy_body: &'static str,
}

const EN: Words = Words {
    open: "Open MonoHub",
    update_to: "Update to {version}…",
    tooltip_update: "MonoHub: version {version} is available",
    stop_macros: "Stop software macros",
    experimental_off: "Turn off experimental lighting",
    read_only: "Read-only mode",
    quit: "Quit",
    profile: "Profile {n}",
    dpi_level: "DPI level {n}: {dpi}",
    charging: "charging",
    full: "full",
    still_title: "MonoHub is still running",
    still_body: "It keeps your lighting and settings working from the system tray. To quit: Quit in the tray menu, or Settings > Quit MonoHub.",
    low_title: "{name} battery is low",
    low_body: "{percent}% left. Charge it soon.",
    full_title: "{name} is fully charged",
    full_body: "You can unplug it.",
    update_title: "MonoHub {version} is available",
    update_body: "Open MonoHub, or its tray menu, to install it.",
    update_notice_body: "Open MonoHub for the download link.",
    export_macro: "Export macro",
    import_macro: "Import macro",
    save_report: "Save the report",
    busy_title: "MonoHub did not start",
    busy_body: "Another copy of MonoHub, or perihub-cli, is using your devices. Quit it, then open MonoHub again.",
};

const DE: Words = Words {
    open: "MonoHub öffnen",
    update_to: "Auf {version} aktualisieren…",
    tooltip_update: "MonoHub: Version {version} ist verfügbar",
    stop_macros: "Software-Makros stoppen",
    experimental_off: "Experimentelle Beleuchtung ausschalten",
    read_only: "Nur-Lese-Modus",
    quit: "Beenden",
    profile: "Profil {n}",
    dpi_level: "DPI-Stufe {n}: {dpi}",
    charging: "wird geladen",
    full: "voll",
    still_title: "MonoHub läuft noch",
    still_body: "Es hält deine Beleuchtung und Einstellungen aus dem Tray am Laufen. Zum Beenden: Beenden im Tray-Menü oder Einstellungen > MonoHub beenden.",
    low_title: "Akku von {name} ist schwach",
    low_body: "Noch {percent} %. Lade ihn bald auf.",
    full_title: "{name} ist vollständig geladen",
    full_body: "Du kannst das Ladekabel abziehen.",
    update_title: "MonoHub {version} ist verfügbar",
    update_body: "Öffne MonoHub oder sein Tray-Menü, um es zu installieren.",
    update_notice_body: "Öffne MonoHub für den Download-Link.",
    export_macro: "Makro exportieren",
    import_macro: "Makro importieren",
    save_report: "Bericht speichern",
    busy_title: "MonoHub wurde nicht gestartet",
    busy_body: "Eine andere Kopie von MonoHub oder perihub-cli verwendet deine Geräte. Beende sie und öffne MonoHub dann erneut.",
};

const ES: Words = Words {
    open: "Abrir MonoHub",
    update_to: "Actualizar a {version}…",
    tooltip_update: "MonoHub: la versión {version} está disponible",
    stop_macros: "Detener macros de software",
    experimental_off: "Desactivar la iluminación experimental",
    read_only: "Modo de solo lectura",
    quit: "Salir",
    profile: "Perfil {n}",
    dpi_level: "Nivel de DPI {n}: {dpi}",
    charging: "cargando",
    full: "completa",
    still_title: "MonoHub sigue en ejecución",
    still_body: "Mantiene tu iluminación y tus ajustes funcionando desde la bandeja del sistema. Para salir: Salir en el menú de la bandeja, o Ajustes > Salir de MonoHub.",
    low_title: "Batería baja de {name}",
    low_body: "Queda un {percent}%. Cárgala pronto.",
    full_title: "{name} está completamente cargado",
    full_body: "Ya puedes desenchufarlo.",
    update_title: "MonoHub {version} está disponible",
    update_body: "Abre MonoHub, o su menú de la bandeja, para instalarla.",
    update_notice_body: "Abre MonoHub para ver el enlace de descarga.",
    export_macro: "Exportar macro",
    import_macro: "Importar macro",
    save_report: "Guardar el informe",
    busy_title: "MonoHub no se ha iniciado",
    busy_body: "Otra copia de MonoHub, o perihub-cli, está usando tus dispositivos. Ciérrala y vuelve a abrir MonoHub.",
};

const FR: Words = Words {
    open: "Ouvrir MonoHub",
    update_to: "Mettre à jour vers {version}…",
    tooltip_update: "MonoHub : la version {version} est disponible",
    stop_macros: "Arrêter les macros logicielles",
    experimental_off: "Désactiver l’éclairage expérimental",
    read_only: "Mode lecture seule",
    quit: "Quitter",
    profile: "Profil {n}",
    dpi_level: "Niveau DPI {n} : {dpi}",
    charging: "en charge",
    full: "plein",
    still_title: "MonoHub est toujours en cours d’exécution",
    still_body: "Il garde votre éclairage et vos réglages actifs depuis la zone de notification. Pour quitter : Quitter dans le menu de la zone de notification, ou Paramètres > Quitter MonoHub.",
    low_title: "Batterie de {name} faible",
    low_body: "Il reste {percent} %. Pensez à la recharger bientôt.",
    full_title: "{name} est complètement chargé",
    full_body: "Vous pouvez le débrancher.",
    update_title: "MonoHub {version} est disponible",
    update_body: "Ouvrez MonoHub, ou son menu dans la zone de notification, pour l’installer.",
    update_notice_body: "Ouvrez MonoHub pour obtenir le lien de téléchargement.",
    export_macro: "Exporter la macro",
    import_macro: "Importer une macro",
    save_report: "Enregistrer le rapport",
    busy_title: "MonoHub n’a pas démarré",
    busy_body: "Une autre copie de MonoHub, ou perihub-cli, utilise vos périphériques. Quittez-la, puis rouvrez MonoHub.",
};

const IT: Words = Words {
    open: "Apri MonoHub",
    update_to: "Aggiorna a {version}…",
    tooltip_update: "MonoHub: la versione {version} è disponibile",
    stop_macros: "Ferma le macro software",
    experimental_off: "Disattiva l’illuminazione sperimentale",
    read_only: "Modalità di sola lettura",
    quit: "Esci",
    profile: "Profilo {n}",
    dpi_level: "Livello DPI {n}: {dpi}",
    charging: "in carica",
    full: "completa",
    still_title: "MonoHub è ancora in esecuzione",
    still_body: "Mantiene attivi illuminazione e impostazioni dall’area di notifica. Per uscire: Esci nel menu dell’area di notifica, oppure Impostazioni > Esci da MonoHub.",
    low_title: "Batteria di {name} in esaurimento",
    low_body: "Resta il {percent}%. Ricaricala presto.",
    full_title: "{name} è completamente carico",
    full_body: "Puoi scollegarlo.",
    update_title: "MonoHub {version} è disponibile",
    update_body: "Apri MonoHub, o il suo menu nell’area di notifica, per installarla.",
    update_notice_body: "Apri MonoHub per il link di download.",
    export_macro: "Esporta macro",
    import_macro: "Importa macro",
    save_report: "Salva il rapporto",
    busy_title: "MonoHub non si è avviato",
    busy_body: "Un’altra copia di MonoHub, o perihub-cli, sta usando i tuoi dispositivi. Chiudila, poi riapri MonoHub.",
};

const PL: Words = Words {
    open: "Otwórz MonoHub",
    update_to: "Zaktualizuj do {version}…",
    tooltip_update: "MonoHub: dostępna jest wersja {version}",
    stop_macros: "Zatrzymaj makra programowe",
    experimental_off: "Wyłącz eksperymentalne podświetlenie",
    read_only: "Tryb tylko do odczytu",
    quit: "Zakończ",
    profile: "Profil {n}",
    dpi_level: "Poziom DPI {n}: {dpi}",
    charging: "ładowanie",
    full: "pełna",
    still_title: "MonoHub nadal działa",
    still_body: "Dba o podświetlenie i ustawienia z zasobnika systemowego. Aby zakończyć: Zakończ w menu zasobnika albo Ustawienia > Zamknij MonoHub.",
    low_title: "Niski poziom baterii: {name}",
    low_body: "Zostało {percent}%. Naładuj ją wkrótce.",
    full_title: "{name} jest w pełni naładowane",
    full_body: "Możesz je odłączyć.",
    update_title: "MonoHub {version} jest dostępny",
    update_body: "Otwórz MonoHub albo jego menu w zasobniku, aby go zainstalować.",
    update_notice_body: "Otwórz MonoHub, aby zobaczyć link do pobrania.",
    export_macro: "Eksportuj makro",
    import_macro: "Importuj makro",
    save_report: "Zapisz raport",
    busy_title: "MonoHub nie uruchomił się",
    busy_body: "Inna kopia MonoHub albo perihub-cli korzysta z twoich urządzeń. Zamknij ją, a potem otwórz MonoHub ponownie.",
};

const PT_BR: Words = Words {
    open: "Abrir o MonoHub",
    update_to: "Atualizar para {version}…",
    tooltip_update: "MonoHub: a versão {version} está disponível",
    stop_macros: "Parar macros de software",
    experimental_off: "Desativar a iluminação experimental",
    read_only: "Modo somente leitura",
    quit: "Sair",
    profile: "Perfil {n}",
    dpi_level: "Nível de DPI {n}: {dpi}",
    charging: "carregando",
    full: "completa",
    still_title: "O MonoHub continua em execução",
    still_body: "Ele mantém sua iluminação e suas configurações funcionando pela bandeja do sistema. Para sair: Sair no menu da bandeja, ou Configurações > Sair do MonoHub.",
    low_title: "Bateria de {name} fraca",
    low_body: "Restam {percent}%. Carregue em breve.",
    full_title: "{name} está totalmente carregado",
    full_body: "Você já pode desconectá-lo.",
    update_title: "O MonoHub {version} está disponível",
    update_body: "Abra o MonoHub, ou o menu dele na bandeja, para instalar.",
    update_notice_body: "Abra o MonoHub para ver o link de download.",
    export_macro: "Exportar macro",
    import_macro: "Importar macro",
    save_report: "Salvar o relatório",
    busy_title: "O MonoHub não foi iniciado",
    busy_body: "Outra cópia do MonoHub, ou o perihub-cli, está usando seus dispositivos. Feche-a e abra o MonoHub de novo.",
};

const TR: Words = Words {
    open: "MonoHub'ı aç",
    update_to: "{version} sürümüne güncelle…",
    tooltip_update: "MonoHub: {version} sürümü kullanılabilir",
    stop_macros: "Yazılım makrolarını durdur",
    experimental_off: "Deneysel aydınlatmayı kapat",
    read_only: "Salt okunur kip",
    quit: "Çık",
    profile: "Profil {n}",
    dpi_level: "{n}. DPI seviyesi: {dpi}",
    charging: "şarj oluyor",
    full: "dolu",
    still_title: "MonoHub hâlâ çalışıyor",
    still_body: "Aydınlatmanızı ve ayarlarınızı sistem tepsisinden çalışır durumda tutar. Çıkmak için: tepsi menüsünde Çık veya Ayarlar > MonoHub'dan çık.",
    low_title: "{name} pili azaldı",
    low_body: "%{percent} kaldı. Yakında şarj edin.",
    full_title: "{name} tamamen şarj oldu",
    full_body: "Fişten çekebilirsiniz.",
    update_title: "MonoHub {version} kullanılabilir",
    update_body: "Yüklemek için MonoHub’ı veya tepsi menüsünü açın.",
    update_notice_body: "İndirme bağlantısı için MonoHub’ı açın.",
    export_macro: "Makroyu dışa aktar",
    import_macro: "Makroyu içe aktar",
    save_report: "Raporu kaydet",
    busy_title: "MonoHub başlatılmadı",
    busy_body: "MonoHub'ın başka bir kopyası veya perihub-cli aygıtlarınızı kullanıyor. Onu kapatın, sonra MonoHub'ı yeniden açın.",
};

const ZH: Words = Words {
    open: "打开 MonoHub",
    update_to: "更新到 {version}…",
    tooltip_update: "MonoHub：版本 {version} 已发布",
    stop_macros: "停止软件宏",
    experimental_off: "关闭实验性灯光",
    read_only: "只读模式",
    quit: "退出",
    profile: "配置文件 {n}",
    dpi_level: "DPI 档位 {n}：{dpi}",
    charging: "充电中",
    full: "已充满",
    still_title: "MonoHub 仍在运行",
    still_body: "它会从系统托盘继续维持你的灯光和设置。要退出：请在托盘菜单中选择“退出”，或在“设置 > 退出 MonoHub”中退出。",
    low_title: "{name} 电量低",
    low_body: "剩余 {percent}%。请尽快充电。",
    full_title: "{name} 已充满电",
    full_body: "可以拔下充电线了。",
    update_title: "MonoHub {version} 已发布",
    update_body: "打开 MonoHub 或其托盘菜单以安装。",
    update_notice_body: "打开 MonoHub 获取下载链接。",
    export_macro: "导出宏",
    import_macro: "导入宏",
    save_report: "保存报告",
    busy_title: "MonoHub 未启动",
    busy_body: "另一个 MonoHub 或 perihub-cli 正在使用你的设备。请先退出它，然后重新打开 MonoHub。",
};

/// The words of a language.
pub fn words_of(language: Language) -> &'static Words {
    match language {
        Language::En => &EN,
        Language::De => &DE,
        Language::Es => &ES,
        Language::Fr => &FR,
        Language::It => &IT,
        Language::Pl => &PL,
        Language::PtBr => &PT_BR,
        Language::Tr => &TR,
        Language::Zh => &ZH,
    }
}

static LANGUAGE: Mutex<Language> = Mutex::new(Language::En);

/// The language the tray speaks now.
pub fn language() -> Language {
    *LANGUAGE.lock().unwrap_or_else(|e| e.into_inner())
}

/// The words of the language the tray speaks now.
pub fn words() -> &'static Words {
    words_of(language())
}

/// Switches the tray's language (the one saved in the settings, at start). Returns whether it changed.
pub fn set_language(language: Language) -> bool {
    let mut current = LANGUAGE.lock().unwrap_or_else(|e| e.into_inner());
    let changed = *current != language;
    *current = language;
    changed
}

/// Fills the {name} placeholders of a template.
pub fn fill(template: &str, values: &[(&str, &str)]) -> String {
    let mut text = template.to_string();
    for (name, value) in values {
        text = text.replace(&format!("{{{name}}}"), value);
    }
    text
}

/// The window tells the language it shows, at start and whenever the user changes it: the tray menu and
/// tooltip are built again in it, and it is kept for the next start, when there may be no window to ask.
#[tauri::command]
pub fn app_set_language(app: AppHandle, code: String) -> Result<(), String> {
    let language = Language::from_code(&code).ok_or_else(|| format!("no such language: {code}"))?;
    let changed = set_language(language);
    let state = app.state::<AppState>();
    let mut config = state.config.lock().unwrap();
    let saved = config.language.as_deref() != Some(language.code());
    if saved {
        config.language = Some(language.code().to_string());
        if let Err(error) = config.save() {
            log::warn!("cannot save the language: {error}");
        }
    }
    drop(config);
    if changed {
        crate::window::language_changed(&app);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every {placeholder} of a template.
    fn placeholders(text: &str) -> Vec<String> {
        let mut found: Vec<String> =
            text.split('{').skip(1).filter_map(|rest| rest.split_once('}').map(|(name, _)| name.to_string())).collect();
        found.sort();
        found
    }

    fn all(words: &Words) -> Vec<(&'static str, &'static str)> {
        vec![
            ("open", words.open),
            ("update_to", words.update_to),
            ("tooltip_update", words.tooltip_update),
            ("stop_macros", words.stop_macros),
            ("experimental_off", words.experimental_off),
            ("read_only", words.read_only),
            ("quit", words.quit),
            ("profile", words.profile),
            ("dpi_level", words.dpi_level),
            ("charging", words.charging),
            ("full", words.full),
            ("still_title", words.still_title),
            ("still_body", words.still_body),
            ("low_title", words.low_title),
            ("low_body", words.low_body),
            ("full_title", words.full_title),
            ("full_body", words.full_body),
            ("update_title", words.update_title),
            ("update_body", words.update_body),
            ("update_notice_body", words.update_notice_body),
            ("export_macro", words.export_macro),
            ("import_macro", words.import_macro),
            ("save_report", words.save_report),
            ("busy_title", words.busy_title),
            ("busy_body", words.busy_body),
        ]
    }

    #[test]
    fn every_language_has_every_text_with_the_english_placeholders() {
        let english = all(&EN);
        for language in Language::ALL {
            let own = all(words_of(language));
            for ((key, english_text), (_, text)) in english.iter().zip(&own) {
                assert!(!text.is_empty(), "{language:?} {key} is empty");
                assert_eq!(placeholders(text), placeholders(english_text), "{language:?} {key}");
                if language != Language::En && english_text.len() > 25 {
                    assert_ne!(text, english_text, "{language:?} {key} is still English");
                }
            }
        }
    }

    #[test]
    fn language_codes_are_the_interface_codes() {
        for language in Language::ALL {
            assert_eq!(Language::from_code(language.code()), Some(language));
        }
        assert_eq!(Language::from_code("pt_BR"), Some(Language::PtBr));
        assert_eq!(Language::from_code("ja"), None);
    }

    #[test]
    fn placeholders_are_filled() {
        assert_eq!(fill(EN.update_to, &[("version", "0.13.0")]), "Update to 0.13.0…");
        assert_eq!(fill(DE.dpi_level, &[("n", "2"), ("dpi", "1600")]), "DPI-Stufe 2: 1600");
    }
}
