//! Creator panel («المخرج»): one entry point for the creator tools, built on the existing engine
//! commands. Nothing here invents a second command engine: every action dispatches through
//! `FilmcraftApp::session.execute`, the same path the menus, CLI, control channel and MCP use.
//!
//! The coloured icon of each card is the button. A result line under the cards stays visible long
//! enough to read it (the global status bar fades quickly), and the Deepgram key is stored in the
//! OS secure store through `transcript.setDeepgramKey` — never in this file or the project.
//!
//! Automation ids: `creator.generate`, `creator.removePauses`, `creator.createCaptions`,
//! `creator.exportSrt`, `creator.saveDeepgramKey`, `creator.downloadSmall`.

use egui::{Color32, Rect, RichText, vec2};
use serde_json::json;

use crate::FilmcraftApp;
use crate::icons::{self, Icon};

const STATUS_ID: &str = "creator.status";
const PROVIDER_ID: &str = "creator.provider";
const MODEL_ID: &str = "creator.model";
const KEY_ID: &str = "creator.apikey";
const CORRECTIONS_ID: &str = "creator.corrections";
const ASSISTANT_ID: &str = "creator.assistant_request";
const CURVED_TEXT_ID: &str = "creator.curved_text";
const TITLE3D_ID: &str = "creator.title3d";
const WEB_QUERY_ID: &str = "creator.web_query";
const REVIEW_ID: &str = "creator.review";
const DEFAULT_CORRECTIONS: &str = "شايمة=شيماء\nشعمة=شيماء\nالتوليب=التوليد\nالتوليق=التوليد\nدونتهم=دونهم";

pub fn show(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: Rect) {
    let t = app.tokens;
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(vec2(8.0, 8.0))));
    let ui = &mut child;

    let status_id = egui::Id::unique(STATUS_ID);
    let provider_id = egui::Id::unique(PROVIDER_ID);
    let model_id = egui::Id::unique(MODEL_ID);
    let key_id = egui::Id::unique(KEY_ID);
    let corrections_id = egui::Id::unique(CORRECTIONS_ID);
    let mut corrections = ui.data(|d| d.get_temp::<String>(corrections_id).unwrap_or_else(|| DEFAULT_CORRECTIONS.into()));
    let assistant_id = egui::Id::unique(ASSISTANT_ID);
    let mut assistant_request = ui.data(|d| d.get_temp::<String>(assistant_id).unwrap_or_default());
    let curved_id = egui::Id::unique(CURVED_TEXT_ID);
    let mut curved_text = ui.data(|d| d.get_temp::<String>(curved_id).unwrap_or_else(|| "مرحبا".into()));
    let mut curved_radius = ui.data(|d| d.get_temp::<f32>(curved_id.with("radius")).unwrap_or(260.0));
    let title3d_id = egui::Id::unique(TITLE3D_ID);
    let mut title3d_text = ui.data(|d| d.get_temp::<String>(title3d_id).unwrap_or_else(|| "عنوان".into()));
    let web_query_id = egui::Id::unique(WEB_QUERY_ID);
    let mut web_query = ui.data(|d| d.get_temp::<String>(web_query_id).unwrap_or_default());
    let web_results_id = egui::Id::unique("creator.web_results");
    let mut web_results = ui.data(|d| d.get_temp::<String>(web_results_id).unwrap_or_default());
    let review_id = egui::Id::unique(REVIEW_ID);
    let mut review = ui.data(|d| d.get_temp::<String>(review_id).unwrap_or_default());

    let mut provider = ui.data(|d| d.get_temp::<String>(provider_id).unwrap_or_else(|| "local".into()));
    let mut model = ui.data(|d| d.get_temp::<String>(model_id).unwrap_or_else(|| "whisper-small".into()));
    let mut key = ui.data(|d| d.get_temp::<String>(key_id).unwrap_or_default());

    egui::ScrollArea::vertical().id_salt("creator-scroll").auto_shrink([false, false]).show(ui, |ui| {
        egui::Frame::new().fill(t.accent).corner_radius(10.0).inner_margin(14.0).show(ui, |ui| {
            ui.horizontal(|ui| {
                let (_, icon_rect) = ui.allocate_space(vec2(26.0, 26.0));
                icons::paint(ui.painter(), icon_rect, Icon::Sparkle, Color32::WHITE);
                ui.add_space(8.0);
                ui.vertical(|ui| {
                    ui.label(RichText::new("المخرج").size(21.0).strong().color(Color32::WHITE));
                    ui.label(RichText::new("كل أدواتك في مكان واحد — اضغط على الأيقونة").color(Color32::WHITE));
                });
            });
        });
        ui.add_space(10.0);

        ui.collapsing("المساعد الذكي (محلي 100%)", |ui| {
            ui.label(RichText::new("اكتب طلبك بالعربي — هيُحوَّل لخطة أوامر قابلة للمعاينة").color(t.text_dim).small());
            ui.add(egui::TextEdit::singleline(&mut assistant_request).desired_width(f32::INFINITY).hint_text("مثال: شيل السكتات واعمل كابشن عربي"));
            ui.horizontal(|ui| {
                let r = ui.button("معاينة الخطة");
                app.auto.add_response("creator.previewPlan", &r, "معاينة الخطة");
                if r.clicked() {
                    match app.session.execute("assistant.preview", json!({"request": assistant_request.clone()})) {
                        Ok(plan) => set_status(ui, status_id, plan["summary"].as_str().unwrap_or("خطة جاهزة")),
                        Err(e) => set_status(ui, status_id, &e.to_string()),
                    }
                }
                let r = ui.button("تنفيذ");
                app.auto.add_response("creator.executePlan", &r, "تنفيذ خطة المساعد");
                if r.clicked() {
                    match app.session.execute("assistant.execute", json!({"request": assistant_request.clone()})) {
                        Ok(result) => set_status(ui, status_id, result["summary"].as_str().unwrap_or("تم التنفيذ")),
                        Err(e) => set_status(ui, status_id, &e.to_string()),
                    }
                }
            });
        });

        // Local or cloud recognition decides what the first card actually runs.
        ui.horizontal(|ui| {
            ui.selectable_value(&mut provider, "local".into(), "محلي");
            ui.selectable_value(&mut provider, "deepgram".into(), "Deepgram");
        });
        ui.add_space(8.0);

        let (cmd, params) = if provider == "deepgram" {
            ("transcript.deepgram", json!({"language": "ar", "model": "nova-2"}))
        } else {
            ("transcript.generate", json!({"language": "ar", "model": model.clone()}))
        };
        ui.label(RichText::new("١ · النص والكابشن").color(t.accent).strong());
        icon_button(
            app,
            ui,
            status_id,
            "creator.generate",
            Color32::from_rgb(38, 110, 214),
            Icon::Captions,
            "استخراج الكابشن (عربي)",
            "Whisper محلي أو Deepgram — حسب الاختيار",
            cmd,
            params,
        );
        icon_button(
            app,
            ui,
            status_id,
            "creator.removePauses",
            Color32::from_rgb(190, 64, 76),
            Icon::Razor,
            "حذف السكتات",
            "يشيل الصمت الزايدة ويحتفظ بنفس القدر حول الكلام",
            "transcript.removePauses",
            json!({"minSeconds": 0.8, "keepSeconds": 0.15}),
        );
        icon_button(
            app,
            ui,
            status_id,
            "creator.createCaptions",
            Color32::from_rgb(122, 78, 196),
            Icon::Type,
            "إنشاء كابشن",
            "يحوّل الكلمات المستخرجة إلى تراكب كابشن على التايم لاين",
            "transcript.createCaptions",
            json!({"maxChars": 32, "lines": 2}),
        );
        icon_button(
            app,
            ui,
            status_id,
            "creator.exportSrt",
            Color32::from_rgb(40, 150, 110),
            Icon::Export,
            "تصدير SRT",
            "نص عربي بترتيب صحيح — لا نستخدم CEA-608 للعربية",
            "__export_srt__",
            json!({}),
        );
        ui.add_space(4.0);
        ui.label(RichText::new("٢ · الصوت والحركة").color(t.accent).strong());
        icon_button(
            app,
            ui,
            status_id,
            "creator.voicePolish",
            Color32::from_rgb(20, 150, 150),
            Icon::Fx,
            "تحسين الصوت",
            "اختر مقطع صوتي في التايم لاين — تنظيف وتحسين بضغطة",
            "effects.voicePolish",
            json!({}),
        );
        icon_button(
            app,
            ui,
            status_id,
            "creator.alignWords",
            Color32::from_rgb(214, 150, 40),
            Icon::Stopwatch,
            "محاذاة كابشن جاهز",
            "حوّل SRT المستورد إلى توقيت لكل كلمة",
            "captions.alignWords",
            json!({}),
        );
        icon_button(
            app,
            ui,
            status_id,
            "creator.zoomMotion",
            Color32::from_rgb(180, 90, 190),
            Icon::Zoom,
            "حركة الزووم",
            "اختر مقطعًا: تكبير تدريجي 100% ← 115% في خطوة تراجع واحدة",
            "creator.zoomMotion",
            json!({"amount": 115.0}),
        );
        icon_button(
            app,
            ui,
            status_id,
            "creator.podcastStudio",
            Color32::from_rgb(200, 120, 40),
            Icon::Mic,
            "Podcast Studio",
            "ضغطة واحدة: استخراج + حذف سكتات + كابشن + تحسين صوت",
            "creator.podcastStudio",
            json!({"language": "ar", "model": "whisper-small"}),
        );
        icon_button(
            app,
            ui,
            status_id,
            "creator.projectTidy",
            Color32::from_rgb(100, 120, 145),
            Icon::Trash,
            "تنظيم المشروع",
            "يشيل المسارات الفاضية وتراكب الكابشن الفاضية — من غير حذف أي ميديا",
            "creator.projectTidy",
            json!({}),
        );
        icon_button(
            app,
            ui,
            status_id,
            "creator.removeBackground",
            Color32::from_rgb(40, 110, 180),
            Icon::EyeOff,
            "إزالة الخلفية",
            "نموذج محلي U2Netp (4.5 MB) — اختر مقطع فيديو ثم اضغط",
            "creator.removeBackground",
            json!({"threshold": 50.0, "feather": 5.0}),
        );
        icon_button(
            app,
            ui,
            status_id,
            "creator.smartTracker",
            Color32::from_rgb(150, 60, 180),
            Icon::TrackMaskFwd,
            "تتبع ذكي",
            "اختر مقطعًا — قناع في المنتصف يتتبع الحركة تلقائيًا",
            "creator.smartTracker",
            json!({}),
        );

        ui.add_space(8.0);
        let status = ui.data(|d| d.get_temp::<String>(status_id).unwrap_or_default());
        if !status.is_empty() {
            ui.label(RichText::new(status).color(t.accent).small());
        }

        ui.add_space(10.0);
        ui.collapsing("إعدادات النموذج والسحابة", |ui| {
            ui.label(RichText::new("نموذج محلي").color(t.text).strong());
            ui.horizontal(|ui| {
                ui.selectable_value(&mut model, "whisper-base".into(), "base · 290 MB · أسرع");
                ui.selectable_value(&mut model, "whisper-small".into(), "small · 967 MB · أدق");
            });
            let r = ui.button("تنزيل النموذج المختار");
            app.auto.add_response("creator.downloadSmall", &r, "تنزيل النموذج المختار");
            if r.clicked() {
                match app.session.execute("transcript.downloadModel", json!({"model": model.clone()})) {
                    Ok(_) => set_status(ui, status_id, &format!("تم تنزيل {model}")),
                    Err(e) => set_status(ui, status_id, &e.to_string()),
                }
            }
            ui.add_space(8.0);
            ui.label(RichText::new("Deepgram — اختياري، لا يُرسل شيء بدون مفتاحك وموافقتك").color(t.text).strong());
            ui.label(RichText::new("مفتاح API (يُحفظ في مخزن بيانات النظام)").color(t.text_dim).small());
            ui.add(egui::TextEdit::singleline(&mut key).password(true).desired_width(f32::INFINITY).hint_text("الصق المفتاح هنا"));
            let r = ui.button("حفظ المفتاح");
            app.auto.add_response("creator.saveDeepgramKey", &r, "حفظ المفتاح");
            if r.clicked() {
                match app.session.execute("transcript.setDeepgramKey", json!({"apiKey": key.clone()})) {
                    Ok(_) => {
                        key.clear();
                        set_status(ui, status_id, "تم حفظ المفتاح في مخزن بيانات النظام");
                    }
                    Err(e) => set_status(ui, status_id, &e.to_string()),
                }
            }
            if let Ok(r) = app.session.execute("transcript.deepgramKeyStatus", json!({}))
                && r["stored"].as_bool() == Some(true)
            {
                ui.label(RichText::new("✅ مفتاح محفوظ").color(Color32::from_rgb(40, 150, 110)).small());
            }
        });

        ui.add_space(10.0);
        ui.collapsing("ستايلات الكابشن (28)", |ui| {
            ui.label(RichText::new("اضغط ستايل لتطبيقه على مسار الكابشن C1").color(t.text_dim).small());
            ui.horizontal_wrapped(|ui| {
                for (name, params) in caption_styles() {
                    let r = ui.button(&name);
                    app.auto.add_response(&format!("creator.style.{}", name), &r, &name);
                    if r.clicked() {
                        match app.session.execute("captions.setStyle", params) {
                            Ok(_) => set_status(ui, status_id, &format!("تم تطبيق: {name}")),
                            Err(e) => set_status(ui, status_id, &e.to_string()),
                        }
                    }
                }
            });
        });

        ui.add_space(6.0);
        ui.collapsing("مؤثرات صوتية جاهزة", |ui| {
            ui.label(RichText::new("اختر مقطع صوتي أولًا").color(t.text_dim).small());
            for (preset, label) in [("podcast", "بودكاست"), ("clean", "تنظيف"), ("warm", "دافئ"), ("radio", "راديو")] {
                let r = ui.button(label);
                app.auto.add_response(&format!("creator.fx.{preset}"), &r, label);
                if r.clicked() {
                    match app.session.execute("effects.audioFxPreset", json!({"preset": preset})) {
                        Ok(_) => set_status(ui, status_id, &format!("تم تطبيق: {label}")),
                        Err(e) => set_status(ui, status_id, &e.to_string()),
                    }
                }
            }
        });

        ui.add_space(6.0);
        ui.add_space(6.0);
        ui.collapsing("السرعة (Time Flow)", |ui| {
            ui.label(RichText::new("اختر مقطعًا على التايم لاين ثم اضغط السرعة").color(t.text_dim).small());
            for (speed, label) in [(50.0, "0.5× بطيء"), (100.0, "1× عادي"), (150.0, "1.5×"), (200.0, "2× سريع")] {
                let r = ui.button(label);
                app.auto.add_response(&format!("creator.speed.{speed}"), &r, label);
                if r.clicked() {
                    match app.session.execute("clip.speedDuration", json!({"speed": speed})) {
                        Ok(_) => set_status(ui, status_id, &format!("تم تطبيق {label}")),
                        Err(e) => set_status(ui, status_id, &e.to_string()),
                    }
                }
            }
        });

        ui.collapsing("نص على مسار (Curved Text)", |ui| {
            ui.label(RichText::new("اكتب كلمة قصيرة — كل حرف هيبقى طبقة على قوس منحنى").color(t.text_dim).small());
            ui.add(egui::TextEdit::singleline(&mut curved_text).desired_width(f32::INFINITY).hint_text("مرحبا"));
            ui.add(egui::Slider::new(&mut curved_radius, 120.0..=480.0).text("نصف القطر"));
            let r = ui.button("تطبيق النص المنحني");
            app.auto.add_response("creator.applyCurvedText", &r, "تطبيق النص المنحني");
            if r.clicked() {
                match app.session.execute("creator.curvedText", json!({"text": curved_text.clone(), "radius": curved_radius as f64})) {
                    Ok(result) => set_status(ui, status_id, &format!("تم إنشاء {} حرفًا على القوس", result["characters"])),
                    Err(e) => set_status(ui, status_id, &e.to_string()),
                }
            }
        });

        ui.collapsing("عنوان 3D / كاروسيل", |ui| {
            ui.label(RichText::new("عنوان 3D: طبقات نص متراكبة (تأثير بصري مش محرك 3D حقيقي)").color(t.text_dim).small());
            ui.add(egui::TextEdit::singleline(&mut title3d_text).desired_width(f32::INFINITY).hint_text("عنوان"));
            let r = ui.button("تطبيق عنوان 3D");
            app.auto.add_response("creator.apply3D", &r, "تطبيق عنوان 3D");
            if r.clicked() {
                match app.session.execute("creator.title3D", json!({"text": title3d_text.clone()})) {
                    Ok(result) => set_status(ui, status_id, &format!("تم إنشاء {} طبقة", result["layers"])),
                    Err(e) => set_status(ui, status_id, &e.to_string()),
                }
            }
            ui.add_space(6.0);
            ui.label(RichText::new("كاروسيل: يرتب أول 8 ملفات وسائط على مسار جديد مع زووم لكل مقطع").color(t.text_dim).small());
            let r = ui.button("إنشاء كاروسيل");
            app.auto.add_response("creator.applyCarousel", &r, "إنشاء كاروسيل");
            if r.clicked() {
                match app.session.execute("creator.carousel", json!({})) {
                    Ok(result) => set_status(ui, status_id, &format!("كاروسيل: {} مقطع", result["clips"])),
                    Err(e) => set_status(ui, status_id, &e.to_string()),
                }
            }
        });

        ui.collapsing("أيقونات وإيموشن / رسم على الإطار", |ui| {
            ui.label(RichText::new("اضغط أيقونة لإضافتها فوق الفيديو عند رأس الزمن (3 ثوانٍ)").color(t.text_dim).small());
            ui.horizontal_wrapped(|ui| {
                for (i, emoji) in ["⭐", "❤️", "🔥", "👍", "✅", "🎬", "😊", "🚀", "💡", "🎯", "😍", "👏", "🎉", "💯", "✨", "📌"].iter().enumerate()
                {
                    let r = ui.button(*emoji);
                    app.auto.add_response(&format!("creator.emoji.{i}"), &r, emoji);
                    if r.clicked() {
                        match app.session.execute("creator.addSticker", json!({"text": emoji, "seconds": 3.0})) {
                            Ok(_) => set_status(ui, status_id, &format!("أُضيف {emoji}")),
                            Err(e) => set_status(ui, status_id, &e.to_string()),
                        }
                    }
                }
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                for (shape, label) in [("rectangle", "مستطيل"), ("ellipse", "دائرة")] {
                    let r = ui.button(label);
                    app.auto.add_response(&format!("creator.shape.{shape}"), &r, label);
                    if r.clicked() {
                        match app.session.execute("creator.addShape", json!({"shape": shape, "seconds": 3.0})) {
                            Ok(_) => set_status(ui, status_id, &format!("أُضيف {label}")),
                            Err(e) => set_status(ui, status_id, &e.to_string()),
                        }
                    }
                }
            });
        });

        ui.collapsing("فصل الأصوات", |ui| {
            ui.label(RichText::new("نموذج Demucs محلي 304 MB — يُنزَّل عند الطلب. لا يُرسل أي صوت للإنترنت.").color(t.text_dim).small());
            let installed = app.session.execute("assistant.models", json!({})).is_ok() && filmcraft_render::source_sep::available();
            if installed {
                ui.label(RichText::new("✅ النموذج جاهز").color(Color32::from_rgb(40, 150, 110)).small());
            }
            let r = ui.button("تنزيل نموذج فصل الأصوات");
            app.auto.add_response("creator.downloadSeparation", &r, "تنزيل نموذج فصل الأصوات");
            if r.clicked() {
                match app.session.execute("creator.downloadSeparationModel", json!({})) {
                    Ok(result) => set_status(ui, status_id, &format!("تم تنزيل {} MB", result["bytes"].as_u64().unwrap_or(0) / 1_000_000)),
                    Err(e) => set_status(ui, status_id, &e.to_string()),
                }
            }
            let r = ui.button("فصل الصوت عن الموسيقى");
            app.auto.add_response("creator.voiceSplit", &r, "فصل الصوت عن الموسيقى");
            if r.clicked() {
                let dir = std::env::var("USERPROFILE").unwrap_or_else(|_| ".".into()) + "/Downloads";
                match app.session.execute("creator.voiceSplit", json!({"dir": dir})) {
                    Ok(result) => set_status(ui, status_id, &format!("تم: {} / {}", result["vocals"], result["accompaniment"])),
                    Err(e) => set_status(ui, status_id, &e.to_string()),
                }
            }
        });

        ui.collapsing("بحث ويب / تنزيل وسائط", |ui| {
            ui.label(RichText::new("بحث في وسائط المشاع الإبداعي (Openverse) — لا شيء يُرسل إلا بعد ضغط زر البحث").color(t.text_dim).small());
            ui.add(egui::TextEdit::singleline(&mut web_query).desired_width(f32::INFINITY).hint_text("ابحث عن صورة أو صوت"));
            let r = ui.button("بحث (موافقة صريحة)");
            app.auto.add_response("creator.webSearch", &r, "بحث ويب");
            if r.clicked() {
                match app.session.execute("media.webSearch", json!({"query": web_query.clone(), "consent": true})) {
                    Ok(result) => {
                        web_results = result.to_string();
                        set_status(ui, status_id, &format!("{} نتيجة", result["count"]));
                    }
                    Err(e) => set_status(ui, status_id, &e.to_string()),
                }
            }
            if let Ok(value) = serde_json::from_str::<serde_json::Value>(&web_results)
                && let Some(items) = value["results"].as_array()
            {
                for item in items.iter().take(8) {
                    let title = item["title"].as_str().unwrap_or("بدون عنوان");
                    let licence = item["license"].as_str().unwrap_or("");
                    ui.label(RichText::new(format!("{title} · {licence}")).small());
                    let r = ui.button("تنزيل");
                    app.auto.add_response(&format!("creator.download.{}", item["id"].as_str().unwrap_or("")), &r, title);
                    if r.clicked() {
                        let directory = std::env::var("USERPROFILE").unwrap_or_else(|_| ".".into());
                        let path = format!("{directory}/Downloads/{}.bin", item["id"].as_str().unwrap_or("media"));
                        let params = json!({
                            "url": item["url"],
                            "path": path,
                            "attribution": item["attribution"],
                            "consent": true,
                        });
                        match app.session.execute("media.webDownload", params) {
                            Ok(_) => set_status(ui, status_id, "تم التنزيل وتسجيل الإسناد في ملاحظات المشروع"),
                            Err(e) => set_status(ui, status_id, &e.to_string()),
                        }
                    }
                }
            }
        });

        ui.collapsing("قص الشخص (نموذج أدق)", |ui| {
            ui.label(RichText::new("نموذج人物 مخصص 168 MB — يُنزَّل عند الطلب في مجلد بياناتك، مش جوّه البرنامج").color(t.text_dim).small());
            let r = ui.button("تنزيل نموذج الشخص");
            app.auto.add_response("creator.downloadHumanModel", &r, "تنزيل نموذج الشخص");
            if r.clicked() {
                match app.session.execute("creator.downloadSegmentationModel", json!({})) {
                    Ok(result) => set_status(ui, status_id, &format!("تم تنزيل {} MB", result["bytes"].as_u64().unwrap_or(0) / 1_000_000)),
                    Err(e) => set_status(ui, status_id, &e.to_string()),
                }
            }
            ui.horizontal(|ui| {
                let r = ui.button("استخدام نموذج الشخص");
                app.auto.add_response("creator.useHumanModel", &r, "استخدام نموذج الشخص");
                if r.clicked() {
                    match app.session.execute("creator.useSegmentationModel", json!({"model": "human"})) {
                        Ok(_) => set_status(ui, status_id, "تم تفعيل نموذج قص الشخص"),
                        Err(e) => set_status(ui, status_id, &e.to_string()),
                    }
                }
                let r = ui.button("الخفيف");
                app.auto.add_response("creator.useLightModel", &r, "العودة للنموذج الخفيف");
                if r.clicked() {
                    let _ = app.session.execute("creator.useSegmentationModel", json!({"model": "u2netp"}));
                    set_status(ui, status_id, "تم تفعيل النموذج الخفيف");
                }
            });
        });

        ui.collapsing("Safe Zones", |ui| {
            let enabled_id = safe_zones_id();
            let platform_id = safe_zones_platform_id();
            let mut enabled = ui.data(|d| d.get_temp::<bool>(enabled_id).unwrap_or(false));
            let mut platform = ui.data(|d| d.get_temp::<String>(platform_id).unwrap_or_else(|| "youtube".into()));
            ui.checkbox(&mut enabled, "إظهار المناطق الآمنة في المعاينة");
            for (value, label) in [("youtube", "YouTube"), ("instagram", "Instagram 4:5"), ("tiktok", "TikTok 9:16")] {
                ui.selectable_value(&mut platform, value.into(), label);
            }
            ui.data_mut(|d| {
                d.insert_temp(enabled_id, enabled);
                d.insert_temp(platform_id, platform);
            });
        });

        ui.collapsing("مراجعة كلمات الكابشن", |ui| {
            ui.label(RichText::new("اقرأ كل الكابشنات، راجع الكلمات، واضغط على كلمة لإضافتها للتصحيح").color(t.text_dim).small());
            let r = ui.button("اقرأ الكابشن");
            app.auto.add_response("creator.readCaptions", &r, "اقرأ الكابشن");
            if r.clicked() {
                match app.session.execute("captions.listWords", json!({})) {
                    Ok(value) => {
                        review = value.to_string();
                        set_status(ui, status_id, "تمت قراءة الكابشن");
                    }
                    Err(e) => set_status(ui, status_id, &e.to_string()),
                }
            }
            if let Ok(value) = serde_json::from_str::<serde_json::Value>(&review)
                && let Some(words) = value.as_array()
            {
                ui.horizontal_wrapped(|ui| {
                    for entry in words {
                        let word = entry["word"].as_str().unwrap_or_default();
                        let count = entry["count"].as_u64().unwrap_or(0);
                        let r = ui.button(format!("{word} ×{count}"));
                        app.auto.add_response(&format!("creator.word.{word}"), &r, word);
                        if r.clicked() && !word.is_empty() {
                            corrections.push_str(&format!("\n{word}="));
                        }
                    }
                });
                ui.add_space(6.0);
                let r = ui.button("استخراج كل الكلمات للتصحيح");
                app.auto.add_response("creator.extractAllWords", &r, "استخراج كل الكلمات للتصحيح");
                if r.clicked() {
                    let mut added = 0usize;
                    for entry in words {
                        let word = entry["word"].as_str().unwrap_or_default();
                        if word.is_empty() {
                            continue;
                        }
                        let exists = corrections.lines().any(|line| line.split_once('=').is_some_and(|(from, _)| from.trim() == word));
                        if !exists {
                            corrections.push_str(&format!("\n{word}="));
                            added += 1;
                        }
                    }
                    set_status(ui, status_id, &format!("أُضيفت {added} كلمة — اكتب الصح بعد علامة ="));
                }
                ui.add_space(6.0);
                ui.label(RichText::new("اقتراحات معروفة").color(t.text).strong());
                for (wrong, right) in [("شايمة", "شيماء"), ("شعمة", "شيماء"), ("التوليب", "التوليد"), ("التوليق", "التوليد")]
                {
                    if words.iter().any(|e| e["word"].as_str() == Some(wrong)) {
                        let r = ui.button(format!("{wrong} → {right}"));
                        app.auto.add_response(&format!("creator.suggest.{wrong}"), &r, right);
                        if r.clicked() {
                            let pair = format!("{wrong}={right}");
                            if !corrections.contains(&pair) {
                                corrections.push_str(&format!("\n{pair}"));
                            }
                            set_status(ui, status_id, &format!("أُضيف: {pair}"));
                        }
                    }
                }
            }
        });

        ui.collapsing("تصحيح الكلمات", |ui| {
            ui.label(RichText::new("سطر لكل كلمة: الخطأ=الصحيح — يُطبَّق على كل الكابشنات في خطوة تراجع واحدة").color(t.text_dim).small());
            ui.add(egui::TextEdit::multiline(&mut corrections).desired_width(f32::INFINITY).desired_rows(5).hint_text("شايمة=شيماء"));
            let r = ui.button("تطبيق على الكابشن");
            app.auto.add_response("creator.applyCorrections", &r, "تطبيق على الكابشن");
            if r.clicked() {
                let pairs: Vec<serde_json::Value> = corrections
                    .lines()
                    .filter_map(|line| line.split_once('='))
                    .filter(|(from, to)| !from.trim().is_empty() && !to.trim().is_empty())
                    .map(|(from, to)| json!({"from": from.trim(), "to": to.trim()}))
                    .collect();
                match app.session.execute("captions.applyCorrections", json!({"pairs": pairs})) {
                    Ok(result) => set_status(ui, status_id, &format!("تم تصحيح {} كابشن", result["replaced"])),
                    Err(e) => set_status(ui, status_id, &e.to_string()),
                }
            }
        });

        ui.data_mut(|d| {
            d.insert_temp(web_results_id, web_results);
            d.insert_temp(web_query_id, web_query);
            d.insert_temp(title3d_id, title3d_text);
            d.insert_temp(curved_id.with("radius"), curved_radius);
            d.insert_temp(curved_id, curved_text);
            d.insert_temp(assistant_id, assistant_request);
            d.insert_temp(review_id, review);
            d.insert_temp(corrections_id, corrections);
            d.insert_temp(provider_id, provider);
            d.insert_temp(model_id, model);
            d.insert_temp(key_id, key);
        });
    });
}

/// Deterministic ids shared with the Program monitor so the checkbox there follows this panel.
pub fn safe_zones_id() -> egui::Id {
    egui::Id::NULL.with("creator.safe_zones")
}

pub fn safe_zones_platform_id() -> egui::Id {
    egui::Id::NULL.with("creator.safe_zones.platform")
}

/// Draw the selected platform's safe area on top of the Program picture.
pub fn safe_zone_overlay(ui: &mut egui::Ui, pic: Rect) {
    if !ui.data(|d| d.get_temp::<bool>(safe_zones_id()).unwrap_or(false)) {
        return;
    }
    let platform = ui.data(|d| d.get_temp::<String>(safe_zones_platform_id()).unwrap_or_else(|| "youtube".into()));
    let colour = egui::Color32::from_rgba_premultiplied(255, 255, 255, 190);
    let frame = |aspect: f32| {
        let current = pic.width() / pic.height().max(1.0);
        if current > aspect {
            let w = pic.height() * aspect;
            Rect::from_center_size(pic.center(), vec2(w, pic.height()))
        } else {
            let h = pic.width() / aspect;
            Rect::from_center_size(pic.center(), vec2(pic.width(), h))
        }
    };
    let (rect, label) = match platform.as_str() {
        "instagram" => (frame(4.0 / 5.0), "Instagram 4:5"),
        "tiktok" => (frame(9.0 / 16.0), "TikTok 9:16"),
        _ => (pic.shrink2(vec2(pic.width() * 0.1, pic.height() * 0.1)), "YouTube · 10%"),
    };
    ui.painter().rect_stroke(rect, 0.0, egui::Stroke::new(2.0, colour), egui::StrokeKind::Middle);
    let font = egui::TextStyle::Small.resolve(ui.style());
    ui.painter().text(rect.min + vec2(6.0, 4.0), egui::Align2::LEFT_TOP, label, font, colour);
}

fn set_status(ui: &mut egui::Ui, id: egui::Id, message: &str) {
    ui.data_mut(|d| d.insert_temp(id, message.to_string()));
    ui.ctx().request_repaint();
}

/// The coloured icon *is* the action button: a tap runs the engine command.
#[allow(clippy::too_many_arguments)]
fn icon_button(
    app: &mut FilmcraftApp,
    ui: &mut egui::Ui,
    status_id: egui::Id,
    id: &str,
    colour: Color32,
    icon: Icon,
    title: &str,
    hint: &str,
    cmd: &str,
    params: serde_json::Value,
) {
    ui.group(|ui| {
        ui.horizontal_top(|ui| {
            // A real egui button: coloured square, rounded corners and hover feedback, so it
            // reads and behaves as a button instead of a flat drawing.
            let button = ui.add_sized([36.0, 36.0], egui::Button::new("").corner_radius(10.0).fill(colour)).on_hover_text(hint);
            icons::paint(ui.painter(), button.rect.shrink(8.0), icon, Color32::WHITE);
            app.auto.add_response(id, &button, title);
            ui.add_space(8.0);
            ui.vertical(|ui| {
                ui.label(RichText::new(title).color(app.tokens.text).strong());
                ui.label(RichText::new(hint).color(app.tokens.text_dim).small());
            });
            if button.clicked() {
                let outcome = if cmd == "__export_srt__" {
                    match crate::panels::caption_export::open(app, ui.ctx(), &json!({"format": "srt"})) {
                        Ok(_) => "اختر مكان حفظ ملف SRT".to_string(),
                        Err(e) => e,
                    }
                } else {
                    match app.session.execute(cmd, params) {
                        Ok(result) => format!("تم: {title} — {}", short_result(&result)),
                        Err(e) => friendly_error(cmd, &e.to_string()),
                    }
                };
                set_status(ui, status_id, &outcome);
                app.ui.status = outcome;
            }
        });
    });
    ui.add_space(6.0);
}

/// 28 Arabic-safe caption presets built from the bundled fonts and a few readable colour schemes.
/// All use `captions.setStyle`, the same command the Properties panel uses — no parallel styling path.
fn caption_styles() -> Vec<(String, serde_json::Value)> {
    let fonts = [("Tajawal", "تجوال"), ("Cairo", "كايرو"), ("Noto Sans Arabic", "نوتو عربي")];
    let colours = [("#ffffffff", "أبيض"), ("#ffffd5ff", "أصفر"), ("#4fd1ffff", "سماوي"), ("#ff69b4ff", "وردي")];
    let mut out = Vec::new();
    for (font, font_label) in fonts {
        for (colour, colour_label) in colours {
            for background in [true, false] {
                let name = format!("{font_label} · {colour_label} · {}", if background { "خلفية" } else { "بدون" });
                let params = json!({
                    "track": "C1",
                    "font": font,
                    "fontStyle": "Bold",
                    "size": 54.0,
                    "color": colour,
                    "background": background,
                    "backgroundColor": "#000000bf",
                    "align": "center",
                    "anchor": "bottom",
                    "outline": 2.0,
                    "lineSpacing": 1.25
                });
                out.push((name, params));
            }
        }
    }
    out.truncate(28);
    out
}

/// Engine errors are English; translate the common ones the Creator cards can hit.
fn friendly_error(cmd: &str, error: &str) -> String {
    if error.contains("no transcript") || cmd == "transcript.removePauses" && error.contains("not available") {
        "اعمل «استخراج الكابشن» الأول قبل حذف السكتات".into()
    } else if error.contains("nothing to transcribe") {
        "الصق مقطعًا في التايم لاين أو اختر ملفًا أولًا".into()
    } else if error.contains("select clips") || error.contains("no clips selected") {
        "اختر مقطعًا على التايم لاين أولًا".into()
    } else if error.contains("no caption track") {
        "اعمل «إنشاء كابشن» أولًا".into()
    } else {
        format!("خطأ: {error}")
    }
}

fn short_result(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::Array(items) => format!("{} عنصر", items.len()),
        serde_json::Value::Object(map) if map.contains_key("words") => format!("{} كلمة", map["words"]),
        serde_json::Value::Null => "تم".into(),
        other => other.to_string().chars().take(80).collect(),
    }
}
