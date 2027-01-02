//! AI & Services preferences page with fluid field layouts, semantic badges, and collapsible RAG config.

use super::{
    Preferences,
    components::{
        BadgeTone, RowSpec, TypeScale, reset_icon_btn, segmented_control,
        settings_group, settings_section, status_badge, toggle_switch,
    },
};
use crate::i18n::{common as common_i18n, preferences as p};
use crate::model::{AiSettings, AppSettings, RagConfig, ToolExecutionView};
use crate::theme::color as rgb;
use crate::ui::{FolioTooltipExt, RADIUS, SPACING};
use gpui_kit::{assets::IconName, *};

impl Preferences {
    pub(super) fn render_api(
        &self,
        scale: TypeScale,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = self.settings.theme.palette;
        let defaults = AppSettings::default();
        let ai_defaults = AiSettings::default();
        let rag_defaults = RagConfig::default();

        let ai_ready = !self.settings.ai.base_url.trim().is_empty();
        let ocr_ready = !crate::rag::ocr::resolve_ocr_token(&self.settings.rag).is_empty();
        let baidu_ready = !self.settings.translate.baidu_app_id.trim().is_empty()
            && !self.settings.translate.baidu_api_key.trim().is_empty();

        let copy_btn = |id: &'static str, value: String, copied: bool, cx: &Context<Self>| {
            let tip = if copied {
                common_i18n::COPIED.get()
            } else {
                common_i18n::COPY.get()
            };
            div()
                .id(id)
                .w(px(32.))
                .h(px(32.))
                .rounded(RADIUS.control)
                .flex()
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .cursor_pointer()
                .text_color(if copied {
                    rgb(palette.accent)
                } else {
                    rgb(palette.muted)
                })
                .hover(|s| s.bg(rgb(palette.hover)).text_color(rgb(palette.text)))
                .active(|s| s.bg(rgb(palette.pressed)))
                .folio_tooltip("preferences-services", tip)
                .child(
                    crate::ui::icon(if copied {
                        IconName::Check
                    } else {
                        IconName::Copy
                    })
                    .size(px(14.)),
                )
                .on_click(cx.listener(move |panel, _, _, cx| {
                    panel.copy_api_value(id, value.clone(), cx);
                }))
        };

        // --- Section 1: AI Service ---
        let tool_views = [
            (ToolExecutionView::Minimal, p::TOOL_VIEW_MINIMAL.get()),
            (ToolExecutionView::Standard, p::TOOL_VIEW_STANDARD.get()),
            (ToolExecutionView::Detailed, p::TOOL_VIEW_DETAILED.get()),
        ];
        let tool_view_row = RowSpec::new(p::TOOL_EXECUTION_VIEW.get())
            .desc(p::TOOL_EXECUTION_VIEW_DESC.get())
            .highlighted(self.is_highlighted("tool-execution-view"))
            .reset(
                (self.settings.tool_execution_view != defaults.tool_execution_view).then(|| {
                    reset_icon_btn("reset-tool-view", palette)
                        .on_click(cx.listener(|panel, _, _, cx| {
                            panel.settings.tool_execution_view =
                                AppSettings::default().tool_execution_view;
                            panel.changed(cx);
                        }))
                        .into_any_element()
                }),
            )
            .control(segmented_control(
                "tool-execution-view",
                &tool_views,
                self.settings.tool_execution_view,
                palette,
                scale,
                cx,
                |panel, next, _, cx| {
                    panel.settings.tool_execution_view = next;
                    panel.changed(cx);
                },
            ))
            .render(palette, scale);

        let base_url_row = RowSpec::new("Base URL")
            .highlighted(self.is_highlighted("ai-service"))
            .reset((self.settings.ai.base_url != ai_defaults.base_url).then(|| {
                reset_icon_btn("reset-ai-base-url", palette)
                    .on_click(cx.listener(|panel, _, window, cx| {
                        let default_url = AiSettings::default().base_url;
                        panel.settings.ai.base_url = default_url.clone();
                        panel.ai_base_url.update(cx, |input, cx| {
                            input.set_value(default_url, window, cx);
                        });
                        panel.changed(cx);
                    }))
                    .into_any_element()
            }))
            .body(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(SPACING.inline)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                crate::ui::TextField::new(&self.ai_base_url)
                                    .surface_bg()
                                    .text_size(scale.base),
                            ),
                    )
                    .child(copy_btn(
                        "copy-ai-base-url",
                        self.settings.ai.base_url.clone(),
                        self.copied_api_field == Some("copy-ai-base-url"),
                        cx,
                    )),
            )
            .render(palette, scale);

        let title_model_row = RowSpec::new(p::TITLE_MODEL_ID.get())
            .body(
                crate::ui::TextField::new(&self.ai_title_model)
                    .surface_bg()
                    .text_size(scale.base),
            )
            .render(palette, scale);

        let exa_row = RowSpec::new("Exa API Key")
            .body(
                crate::ui::TextField::new(&self.ai_exa_key)
                    .surface_bg()
                    .mask_toggle()
                    .text_size(scale.base),
            )
            .render(palette, scale);

        let qianfan_row = RowSpec::new(p::QIANFAN_API_KEY.get())
            .body(
                crate::ui::TextField::new(&self.ai_qianfan_key)
                    .surface_bg()
                    .mask_toggle()
                    .text_size(scale.base),
            )
            .render(palette, scale);

        let ai_badge = status_badge(
            if ai_ready {
                p::CONFIGURED.get()
            } else {
                p::ENTER_ADDRESS.get()
            },
            if ai_ready {
                BadgeTone::Success
            } else {
                BadgeTone::Warning
            },
            palette,
            scale,
        )
        .into_any_element();

        // --- Section 2: RAG & PaddleOCR ---
        let ocr_row = RowSpec::new("PaddleOCR Token")
            .highlighted(self.is_highlighted("rag-ocr"))
            .body(
                crate::ui::TextField::new(&self.rag_ocr_token)
                    .surface_bg()
                    .mask_toggle()
                    .text_size(scale.base),
            )
            .render(palette, scale);

        let auto_manage_row = RowSpec::new(p::RAG_AUTO_MANAGE.get())
            .desc(p::RAG_AUTO_MANAGE_DESC.get())
            .highlighted(self.is_highlighted("rag-auto-manage"))
            .reset(
                (self.settings.rag.auto_manage_server != rag_defaults.auto_manage_server).then(
                    || {
                        reset_icon_btn("reset-rag-auto-manage", palette)
                            .on_click(cx.listener(|panel, _, _, cx| {
                                panel.settings.rag.auto_manage_server =
                                    RagConfig::default().auto_manage_server;
                                panel.changed(cx);
                            }))
                            .into_any_element()
                    },
                ),
            )
            .control(
                toggle_switch(
                    "toggle-rag-auto-manage",
                    self.settings.rag.auto_manage_server,
                    palette,
                )
                .on_click(cx.listener(|panel, _, _, cx| {
                    panel.settings.rag.auto_manage_server =
                        !panel.settings.rag.auto_manage_server;
                    panel.changed(cx);
                })),
            )
            .render(palette, scale);

        let server_bin_row = RowSpec::new("llama-server")
            .body(
                crate::ui::TextField::new(&self.rag_server_bin)
                    .surface_bg()
                    .text_size(scale.base),
            )
            .render(palette, scale);

        let embed_url_row = RowSpec::new("Embedding URL")
            .reset((self.settings.rag.embed_url != rag_defaults.embed_url).then(|| {
                reset_icon_btn("reset-rag-embed-url", palette)
                    .on_click(cx.listener(|panel, _, window, cx| {
                        let default_url = RagConfig::default().embed_url;
                        panel.settings.rag.embed_url = default_url.clone();
                        panel.rag_embed_url.update(cx, |input, cx| {
                            input.set_value(default_url, window, cx);
                        });
                        panel.changed(cx);
                    }))
                    .into_any_element()
            }))
            .body(
                crate::ui::TextField::new(&self.rag_embed_url)
                    .surface_bg()
                    .text_size(scale.base),
            )
            .render(palette, scale);

        let embed_gguf_row = RowSpec::new("Embedding GGUF")
            .body(
                crate::ui::TextField::new(&self.rag_embed_model_path)
                    .surface_bg()
                    .text_size(scale.base),
            )
            .render(palette, scale);

        let rerank_url_row = RowSpec::new("Rerank URL")
            .reset((self.settings.rag.rerank_url != rag_defaults.rerank_url).then(|| {
                reset_icon_btn("reset-rag-rerank-url", palette)
                    .on_click(cx.listener(|panel, _, window, cx| {
                        let default_url = RagConfig::default().rerank_url;
                        panel.settings.rag.rerank_url = default_url.clone();
                        panel.rag_rerank_url.update(cx, |input, cx| {
                            input.set_value(default_url, window, cx);
                        });
                        panel.changed(cx);
                    }))
                    .into_any_element()
            }))
            .body(
                crate::ui::TextField::new(&self.rag_rerank_url)
                    .surface_bg()
                    .text_size(scale.base),
            )
            .render(palette, scale);

        let rerank_gguf_row = RowSpec::new("Rerank GGUF")
            .body(
                crate::ui::TextField::new(&self.rag_rerank_model_path)
                    .surface_bg()
                    .text_size(scale.base),
            )
            .render(palette, scale);

        let ocr_badge = status_badge(
            if ocr_ready {
                p::CONFIGURED.get()
            } else {
                p::KEY_REQUIRED.get()
            },
            if ocr_ready {
                BadgeTone::Success
            } else {
                BadgeTone::Warning
            },
            palette,
            scale,
        )
        .into_any_element();

        // --- Section 3: Translation ---
        let google_row = RowSpec::new(p::GOOGLE_TRANSLATE_TITLE.get())
            .desc(p::GOOGLE_TRANSLATE_DESC.get())
            .highlighted(self.is_highlighted("translate-service"))
            .control(status_badge(
                p::ZERO_CONFIG.get(),
                BadgeTone::Success,
                palette,
                scale,
            ))
            .render(palette, scale);

        let baidu_row = RowSpec::new(p::BAIDU_TRANSLATE_TITLE.get())
            .control(status_badge(
                if baidu_ready {
                    p::CONFIGURED.get()
                } else {
                    p::KEY_REQUIRED.get()
                },
                if baidu_ready {
                    BadgeTone::Accent
                } else {
                    BadgeTone::Warning
                },
                palette,
                scale,
            ))
            .body(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(SPACING.stack)
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .gap(SPACING.inline_tight)
                            .child(
                                div()
                                    .text_size(scale.sub)
                                    .text_color(rgb(palette.muted))
                                    .child("APP ID"),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .gap(SPACING.inline)
                                    .child(
                                        div().flex_1().min_w_0().child(
                                            crate::ui::TextField::new(&self.baidu_app_id)
                                                .surface_bg()
                                                .mask_toggle()
                                                .text_size(scale.base),
                                        ),
                                    )
                                    .child(copy_btn(
                                        "copy-baidu-app-id",
                                        self.settings.translate.baidu_app_id.clone(),
                                        self.copied_api_field == Some("copy-baidu-app-id"),
                                        cx,
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .gap(SPACING.inline_tight)
                            .child(
                                div()
                                    .text_size(scale.sub)
                                    .text_color(rgb(palette.muted))
                                    .child(p::API_KEY_SECRET_LABEL.get()),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .gap(SPACING.inline)
                                    .child(
                                        div().flex_1().min_w_0().child(
                                            crate::ui::TextField::new(&self.baidu_api_key)
                                                .surface_bg()
                                                .mask_toggle()
                                                .text_size(scale.base),
                                        ),
                                    )
                                    .child(copy_btn(
                                        "copy-baidu-api-key",
                                        self.settings.translate.baidu_api_key.clone(),
                                        self.copied_api_field == Some("copy-baidu-api-key"),
                                        cx,
                                    )),
                            ),
                    ),
            )
            .render(palette, scale);

        let scholar_defaults = crate::model::ScholarSettings::default();
        let s2_configured = !self.settings.scholar.s2_api_key.trim().is_empty();
        let scholar_badge = s2_configured.then(|| {
            status_badge(p::CONFIGURED.get(), BadgeTone::Success, palette, scale).into_any_element()
        });

        let scholar_s2_row = RowSpec::new(p::SCHOLAR_S2_KEY.get())
            .highlighted(self.is_highlighted("scholar-service"))
            .body(
                crate::ui::TextField::new(&self.scholar_s2_key)
                    .surface_bg()
                    .mask_toggle()
                    .text_size(scale.base),
            )
            .render(palette, scale);

        let scholar_dir_row = RowSpec::new(p::SCHOLAR_IMPORT_DIR.get())
            .desc(p::SCHOLAR_IMPORT_DIR_DESC.get())
            .reset(
                (self.settings.scholar.default_import_dir != scholar_defaults.default_import_dir)
                    .then(|| {
                        reset_icon_btn("reset-scholar-import-dir", palette)
                            .on_click(cx.listener(|panel, _, window, cx| {
                                let def = crate::model::ScholarSettings::default().default_import_dir;
                                panel.settings.scholar.default_import_dir = def.clone();
                                panel.scholar_import_dir.update(cx, |input, cx| {
                                    input.set_value(def, window, cx);
                                });
                                panel.changed(cx);
                            }))
                            .into_any_element()
                    }),
            )
            .body(
                crate::ui::TextField::new(&self.scholar_import_dir)
                    .surface_bg()
                    .text_size(scale.base),
            )
            .render(palette, scale);

        div()
            .flex()
            .flex_col()
            .gap(SPACING.section)
            .child(settings_section(
                p::AI_SERVICE_TITLE.get(),
                Some(p::AI_SERVICE_DESC.get()),
                Some(ai_badge),
                settings_group(
                    vec![
                        tool_view_row,
                        base_url_row,
                        title_model_row,
                        exa_row,
                        qianfan_row,
                    ],
                    palette,
                ),
                palette,
                scale,
            ))
            .child(settings_section(
                p::SCHOLAR_SERVICE_TITLE.get(),
                Some(p::SCHOLAR_SERVICE_DESC.get()),
                scholar_badge,
                settings_group(vec![scholar_s2_row, scholar_dir_row], palette),
                palette,
                scale,
            ))
            .child(settings_section(
                p::RAG_SERVICE_TITLE.get(),
                Some(p::RAG_SERVICE_DESC.get()),
                Some(ocr_badge),
                settings_group(
                    vec![
                        ocr_row,
                        auto_manage_row,
                        server_bin_row,
                        embed_url_row,
                        embed_gguf_row,
                        rerank_url_row,
                        rerank_gguf_row,
                    ],
                    palette,
                ),
                palette,
                scale,
            ))
            .child(settings_section(
                p::TRANSLATE_SERVICE_TITLE.get(),
                Some(p::TRANSLATE_SERVICE_DESC.get()),
                None,
                settings_group(vec![google_row, baidu_row], palette),
                palette,
                scale,
            ))
            .into_any_element()
    }
}
