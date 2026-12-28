use super::{TranslateDictEntry, TranslateResult};
use crate::model::TranslateSettings;
use std::time::{SystemTime, UNIX_EPOCH};
use url::form_urlencoded;

pub(super) fn translate_google_then_baidu(
    text: &str,
    target_lang: &str,
    settings: &TranslateSettings,
) -> Result<TranslateResult, String> {
    let baidu_ready =
        !settings.baidu_app_id.trim().is_empty() && !settings.baidu_api_key.trim().is_empty();
    let google_timeout = if baidu_ready { 2_500 } else { 4_500 };
    match google_translate(text, target_lang, google_timeout) {
        Ok(res) => Ok(res),
        Err(google_err) => {
            if !baidu_ready {
                return Err(google_err);
            }
            baidu_translate(
                text,
                target_lang,
                settings.baidu_app_id.trim(),
                settings.baidu_api_key.trim(),
            )
            .map_err(|baidu_err| crate::i18n::media::err_google_and_baidu(&google_err, &baidu_err))
        }
    }
}

fn google_translate(
    text: &str,
    target_lang: &str,
    connect_timeout_ms: i32,
) -> Result<TranslateResult, String> {
    let tl = if target_lang == "zh" { "zh-CN" } else { target_lang };
    let body = form_urlencoded::Serializer::new(String::new())
        .append_pair("client", "gtx")
        .append_pair("sl", "auto")
        .append_pair("tl", tl)
        .append_pair("dt", "t")
        .append_pair("dt", "bd")
        .append_pair("q", text)
        .finish();

    let raw = post_form_https(
        "translate.googleapis.com",
        "/translate_a/single",
        &body,
        connect_timeout_ms,
        true,
        crate::i18n::media::PROVIDER_GOOGLE.get(),
    )?;
    parse_google_response(&raw)
}

fn baidu_translate(
    text: &str,
    target_lang: &str,
    app_id: &str,
    api_key: &str,
) -> Result<TranslateResult, String> {
    if app_id.is_empty() || api_key.is_empty() {
        return Err(crate::i18n::media::ERR_BAIDU_NO_KEYS.get().to_owned());
    }
    let to = if target_lang == "en" { "en" } else { "zh" };
    let salt = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(1_435_660_288)
        .to_string();
    let sign = md5_hex(format!("{app_id}{text}{salt}{api_key}").as_bytes());
    let body = form_urlencoded::Serializer::new(String::new())
        .append_pair("q", text)
        .append_pair("from", "auto")
        .append_pair("to", to)
        .append_pair("appid", app_id)
        .append_pair("salt", &salt)
        .append_pair("sign", &sign)
        .finish();

    let raw = post_form_https(
        "fanyi-api.baidu.com",
        "/api/trans/vip/translate",
        &body,
        4_500,
        false,
        crate::i18n::media::PROVIDER_BAIDU.get(),
    )?;
    parse_baidu_response(&raw)
}

fn parse_google_response(raw: &str) -> Result<TranslateResult, String> {
    let json: serde_json::Value =
        serde_json::from_str(raw).map_err(|e| crate::i18n::media::err_parse_google(&e))?;
    let Some(arr) = json.as_array() else {
        return Err(crate::i18n::media::ERR_GOOGLE_FORMAT.get().to_owned());
    };

    let mut translated = String::new();
    if let Some(sentences) = arr.first().and_then(|v| v.as_array()) {
        for seg in sentences {
            if let Some(part) = seg.as_array().and_then(|s| s.first()).and_then(|v| v.as_str()) {
                translated.push_str(part);
            }
        }
    }
    if translated.trim().is_empty() {
        return Err(crate::i18n::media::ERR_NO_TRANSLATION.get().to_owned());
    }

    let detected_lang = arr
        .get(2)
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_owned();

    let mut dict = Vec::new();
    if let Some(entries) = arr.get(1).and_then(|v| v.as_array()) {
        for entry in entries.iter().take(4) {
            let Some(parts) = entry.as_array() else {
                continue;
            };
            let pos = parts
                .first()
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .trim()
                .to_owned();
            let terms: Vec<String> = parts
                .get(1)
                .and_then(|v| v.as_array())
                .map(|list| {
                    list.iter()
                        .filter_map(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .take(5)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            if !terms.is_empty() {
                dict.push(TranslateDictEntry { pos, terms });
            }
        }
    }

    Ok(TranslateResult {
        provider: "Google",
        translated,
        detected_lang,
        dict,
    })
}

fn parse_baidu_response(raw: &str) -> Result<TranslateResult, String> {
    let json: serde_json::Value =
        serde_json::from_str(raw).map_err(|e| crate::i18n::media::err_parse_baidu(&e))?;

    if let Some(code) = json.get("error_code").and_then(|v| {
        v.as_str()
            .map(str::to_owned)
            .or_else(|| v.as_i64().map(|n| n.to_string()))
    }) {
        let msg = json
            .get("error_msg")
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        return Err(crate::i18n::media::err_baidu_code(&code, msg));
    }

    let mut lines = Vec::new();
    if let Some(items) = json.get("trans_result").and_then(|v| v.as_array()) {
        for item in items {
            if let Some(dst) = item.get("dst").and_then(|v| v.as_str()) {
                lines.push(dst);
            }
        }
    }
    let translated = lines.join("\n");
    if translated.trim().is_empty() {
        return Err(crate::i18n::media::ERR_BAIDU_NO_TRANSLATION.get().to_owned());
    }
    let detected_lang = json
        .get("from")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_owned();

    Ok(TranslateResult {
        provider: crate::i18n::media::PROVIDER_BAIDU_SHORT.get(),
        translated,
        detected_lang,
        dict: Vec::new(),
    })
}

fn post_form_https(
    host: &str,
    path: &str,
    form_body: &str,
    connect_timeout_ms: i32,
    use_env_proxy: bool,
    provider_label: &str,
) -> Result<String, String> {
    let response = crate::http::send(crate::http::RequestOptions {
        https: true,
        host,
        port: 443,
        method: "POST",
        path,
        headers: &[("Content-Type", "application/x-www-form-urlencoded; charset=utf-8")],
        body: &[form_body.as_bytes()],
        connect_timeout_ms,
        receive_timeout_ms: 8_000,
        use_system_proxy: true,
        use_env_proxy,
        max_response_bytes: 1_048_576,
        label: provider_label,
    })?;
    if response.status == 429 {
        return Err(crate::i18n::media::http_rate_limit(provider_label));
    }
    if !(200..300).contains(&response.status) {
        return Err(crate::i18n::media::http_status(
            provider_label,
            u32::from(response.status),
        ));
    }
    String::from_utf8(response.body)
        .map_err(|_| crate::i18n::media::http_invalid_utf8(provider_label))
}

fn md5_hex(input: &[u8]) -> String {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22,
        5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20,
        4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23,
        6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613, 0xfd469501,
        0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193, 0xa679438e, 0x49b40821,
        0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d, 0x02441453, 0xd8a1e681, 0xe7d3fbc8,
        0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed, 0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a,
        0xfffa3942, 0x8771f681, 0x6d9d6122, 0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70,
        0x289b7ec6, 0xeaa127fa, 0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665,
        0xf4292244, 0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb, 0xeb86d391,
    ];

    let bit_len = (input.len() as u64).wrapping_mul(8);
    let mut data = input.to_vec();
    data.push(0x80);
    while data.len() % 64 != 56 {
        data.push(0);
    }
    data.extend_from_slice(&bit_len.to_le_bytes());

    let (mut a0, mut b0, mut c0, mut d0) = (0x6745_2301u32, 0xefcd_ab89u32, 0x98ba_dcfeu32, 0x1032_5476u32);
    for chunk in data.chunks_exact(64) {
        let mut m = [0u32; 16];
        for (i, w) in m.iter_mut().enumerate() {
            let off = i * 4;
            *w = u32::from_le_bytes([chunk[off], chunk[off + 1], chunk[off + 2], chunk[off + 3]]);
        }
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for (i, (&s, &k)) in S.iter().zip(K.iter()).enumerate() {
            let (f, g) = match i {
                0..=15 => ((b & c) | ((!b) & d), i),
                16..=31 => ((d & b) | ((!d) & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | (!d)), (7 * i) % 16),
            };
            let temp = d;
            d = c;
            c = b;
            b = b.wrapping_add(a.wrapping_add(f).wrapping_add(k).wrapping_add(m[g]).rotate_left(s));
            a = temp;
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }

    let mut hex = String::with_capacity(32);
    for word in [a0, b0, c0, d0] {
        for byte in word.to_le_bytes() {
            use std::fmt::Write;
            let _ = write!(hex, "{byte:02x}");
        }
    }
    hex
}

#[cfg(test)]
mod tests {
    use super::{md5_hex, parse_baidu_response, parse_google_response};

    #[test]
    fn parses_google_sentences_lang_and_dict() {
        let sample = r#"[
            [["你好，", "Hello, "], ["世界", "world"]],
            [["noun", ["世界", "地球"]]],
            "en"
        ]"#;
        let parsed = parse_google_response(sample).expect("valid google payload");
        assert_eq!(parsed.provider, "Google");
        assert_eq!(parsed.translated, "你好，世界");
        assert_eq!(parsed.detected_lang, "en");
        assert_eq!(parsed.dict.len(), 1);
        assert_eq!(parsed.dict[0].pos, "noun");
        assert_eq!(parsed.dict[0].terms, vec!["世界", "地球"]);
    }

    #[test]
    fn parses_baidu_response_and_error() {
        let ok = r#"{"from":"en","to":"zh","trans_result":[{"src":"hello","dst":"你好"}]}"#;
        let parsed = parse_baidu_response(ok).expect("valid baidu payload");
        assert_eq!(parsed.provider, "百度");
        assert_eq!(parsed.translated, "你好");
        assert_eq!(parsed.detected_lang, "en");

        let err = r#"{"error_code":"54001","error_msg":"Invalid Sign"}"#;
        assert!(parse_baidu_response(err).unwrap_err().contains("54001"));
    }

    #[test]
    fn md5_matches_rfc1321_and_baidu_example() {
        assert_eq!(md5_hex(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(
            md5_hex(b"2015063000000001apple143566028812345678"),
            "f89f9594663708c1605f3d736d01d2d4"
        );
    }
}
