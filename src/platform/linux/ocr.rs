use super::{helper, Desktop};
use crate::platform::{OcrEngine, OcrLine};

fn tesseract_languages(languages: &[&str]) -> String {
    let mut out = Vec::new();
    for hint in languages {
        let lang = hint.to_ascii_lowercase();
        let code = match lang.split('-').next() {
            Some("zh")
                if lang.contains("hant") || lang.ends_with("-tw") || lang.ends_with("-hk") =>
            {
                "chi_tra"
            }
            Some("zh") => "chi_sim",
            Some("ja") => "jpn",
            Some("ko") => "kor",
            Some("en") => "eng",
            Some("fr") => "fra",
            Some("de") => "deu",
            Some("es") => "spa",
            Some("pt") => "por",
            Some("ru") => "rus",
            Some("it") => "ita",
            _ => continue,
        };
        if !out.contains(&code) {
            out.push(code)
        }
    }
    if out.is_empty() {
        out.push("eng")
    }
    out.join("+")
}

fn unspaced(c: char) -> bool {
    matches!(c, '、'..='ヿ' | '㐀'..='鿿' | '豈'..='﫿')
}

fn lines(tsv: &str, width: u32, height: u32) -> Vec<OcrLine> {
    let mut result: Vec<OcrLine> = Vec::new();
    // TSV level 4 contains the entire line rectangle. Its children at
    // level 5 supply text and word-level confidence in the range 0..100.
    let mut active = None;
    for row in tsv.lines() {
        let columns: Vec<_> = row.splitn(12, '\t').collect();
        if columns.len() != 12 {
            continue;
        }
        if columns[0] == "4" {
            active = None;
            let parse = |i: usize| columns[i].parse::<u32>().ok();
            let (Some(x), Some(y), Some(w), Some(h)) = (parse(6), parse(7), parse(8), parse(9))
            else {
                continue;
            };
            if w == 0 || h == 0 || x.saturating_add(w) > width || y.saturating_add(h) > height {
                continue;
            }
            result.push(OcrLine {
                text: String::new(),
                confidence: 0.,
                center: (x as f64 + w as f64 / 2., y as f64 + h as f64 / 2.),
            });
            active = Some(0u32);
        } else if columns[0] == "5" {
            let Some(words) = active.as_mut() else {
                continue;
            };
            let Ok(conf) = columns[10].parse::<f32>() else {
                continue;
            };
            let text = columns[11].trim();
            if text.is_empty() || !conf.is_finite() || conf < 0. {
                continue;
            }
            let line = result.last_mut().expect("line rectangle");
            if !line.text.is_empty()
                && !(line.text.ends_with(unspaced) && text.starts_with(unspaced))
            {
                line.text.push(' ');
            }
            line.text.push_str(text);
            *words += 1;
            line.confidence += ((conf / 100.).min(1.) - line.confidence) / *words as f32;
        }
    }
    result.retain(|line| !line.text.is_empty());
    result
}
impl OcrEngine for Desktop {
    fn recognize(
        &self,
        image: &[u8],
        width: u32,
        height: u32,
        languages: &[&str],
    ) -> Result<Vec<OcrLine>, String> {
        let langs = tesseract_languages(languages);
        let output = helper(
            "tesseract",
            &["stdin", "stdout", "-l", &langs, "tsv"],
            image,
            true,
        )
        .map_err(|e| format!("{e}. Install tesseract-ocr and language data for {langs}"))?;
        Ok(lines(&String::from_utf8_lossy(&output), width, height))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn maps_hints_and_uses_line_coordinates() {
        assert_eq!(
            tesseract_languages(&["zh-Hans", "en-US", "en"]),
            "chi_sim+eng"
        );
        let line = "4\t1\t1\t1\t1\t0\t20\t10\t50\t20\t-1\t\n5\t1\t1\t1\t1\t1\t20\t10\t50\t20\t85.0\tNova\n5\t1\t1\t1\t1\t2\t55\t10\t15\t20\t95.0\tLive";
        let result = lines(line, 100, 40);
        assert_eq!(result[0].text, "Nova Live");
        assert_eq!(result[0].center, (45., 20.));
        assert!(lines(line, 40, 40).is_empty());
    }
}
