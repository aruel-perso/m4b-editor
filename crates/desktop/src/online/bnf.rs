use super::{canonical_language, meaningful, request, valid_language, volume_key};
use anyhow::{ensure, Context, Result};
use m4b_editor_core::Metadata;
use reqwest::Url;
use std::{collections::HashSet, sync::Weak};
use xml::{attribute::OwnedAttribute, reader::XmlEvent, EventReader};

pub(super) const HOST: &str = "catalogue.bnf.fr";
pub(super) const SEARCH_PATH: &str = "/api/SRU";
pub(super) const COVER_PATH: &str = "/couverture";
const LIMIT: usize = 2 * 1024 * 1024;
const MAX_RECORDS: usize = 40;
const SRU: &str = "http://www.loc.gov/zing/srw/";

#[derive(Clone, Debug)]
pub(super) struct Edition {
    pub ark: String,
    pub metadata: Metadata,
    pub original_language: String,
    pub format: String,
    pub cover_id: Option<u64>,
    pub updated: Option<String>,
    pub retrieved: String,
}

pub(super) fn search(
    title: &str,
    author: &str,
    active: &Weak<()>,
) -> Result<(Vec<Edition>, bool, bool)> {
    parse(&request(search_url(title, author)?, LIMIT, active)?)
}

fn search_url(title: &str, author: &str) -> Result<Url> {
    let clauses = [("bib.title", title), ("bib.author", author)]
        .into_iter()
        .filter(|(_, term)| !term.is_empty())
        .map(|(index, term)| {
            let term = term
                .replace('\\', "\\\\")
                .replace('"', "\\\"")
                .replace('*', "\\*")
                .replace('?', "\\?")
                .replace('^', "\\^");
            format!("({index} all \"{term}\")")
        })
        .collect::<Vec<_>>()
        .join(" and ");
    let mut url = Url::parse(&format!("https://{HOST}{SEARCH_PATH}"))?;
    url.query_pairs_mut()
        .append_pair("version", "1.2")
        .append_pair("operation", "searchRetrieve")
        .append_pair("recordSchema", "unimarcxchange")
        .append_pair("maximumRecords", &MAX_RECORDS.to_string())
        .append_pair("query", &clauses);
    Ok(url)
}

pub(super) fn cover_url(id: u64) -> Result<Url> {
    ensure!(id > 0, "Invalid BnF cover identifier");
    let mut url = Url::parse(&format!("https://{HOST}{COVER_PATH}"))?;
    url.query_pairs_mut()
        .append_pair("appName", "NE")
        .append_pair("idImage", &id.to_string())
        .append_pair("couverture", "1");
    Ok(url)
}

#[derive(Default)]
struct Element {
    name: String,
    ns: String,
    attrs: Vec<OwnedAttribute>,
    text: String,
    children: Vec<Element>,
}

impl Element {
    fn named(&self, ns: &str, name: &str) -> bool {
        self.ns == ns && self.name == name
    }

    fn children<'a>(&'a self, ns: &'a str, name: &'a str) -> impl Iterator<Item = &'a Self> {
        self.children.iter().filter(move |e| e.named(ns, name))
    }

    fn child(&self, ns: &str, name: &str) -> Option<&Self> {
        self.children.iter().find(|e| e.named(ns, name))
    }

    fn attr(&self, name: &str) -> &str {
        self.attrs
            .iter()
            .find(|a| a.name.namespace.is_none() && a.name.local_name == name)
            .map_or("", |a| a.value.as_str())
    }

    fn text(&self, limit: usize) -> &str {
        meaningful(&self.text, limit).unwrap_or_default()
    }

    fn value(&self, ns: &str, name: &str, limit: usize) -> &str {
        self.child(ns, name).map_or("", |e| e.text(limit))
    }

    fn marc_fields<'a>(&'a self, tag: &'a str) -> impl Iterator<Item = &'a Self> {
        self.children(&self.ns, "datafield")
            .filter(move |e| e.attr("tag") == tag)
    }

    fn subfields<'a>(&'a self, code: &'a str, limit: usize) -> impl Iterator<Item = &'a str> {
        self.children(&self.ns, "subfield")
            .filter(move |e| e.attr("code") == code)
            .map(move |e| e.text(limit))
            .filter(|s| !s.is_empty())
    }

    fn sub(&self, code: &str, limit: usize) -> &str {
        self.children
            .iter()
            .filter(|e| e.named(&self.ns, "subfield") && e.attr("code") == code)
            .map(|e| e.text(limit))
            .find(|s| !s.is_empty())
            .unwrap_or_default()
    }
}

fn document(bytes: &[u8]) -> Result<Element> {
    ensure!(bytes.len() <= LIMIT, "BnF XML exceeds limit");
    let utf8 = std::str::from_utf8(bytes)?;
    // SRU is UTF-8. Reject DTDs before the XML parser can expand any entity.
    ensure!(
        !utf8.contains("<!DOCTYPE") && !utf8.contains('\0'),
        "Unsupported BnF XML"
    );
    let mut stack = Vec::<Element>::new();
    let mut root = None;
    let mut elements = 0;
    for event in EventReader::new(utf8.as_bytes()) {
        match event? {
            XmlEvent::StartDocument { encoding, .. } => {
                ensure!(
                    encoding.eq_ignore_ascii_case("utf-8"),
                    "Unexpected BnF encoding"
                );
            }
            XmlEvent::StartElement {
                name, attributes, ..
            } => {
                elements += 1;
                ensure!(
                    stack.len() < 32 && elements <= 40_000 && attributes.len() <= 32,
                    "BnF XML structure exceeds limit"
                );
                stack.push(Element {
                    name: name.local_name,
                    ns: name.namespace.unwrap_or_default(),
                    attrs: attributes,
                    ..Element::default()
                });
            }
            XmlEvent::Characters(text) | XmlEvent::CData(text) => {
                if let Some(element) = stack.last_mut() {
                    ensure!(
                        element.text.len() + text.len() <= 65_536,
                        "BnF XML field exceeds limit"
                    );
                    element.text.push_str(&text);
                }
            }
            XmlEvent::EndElement { .. } => {
                let element = stack.pop().context("Malformed BnF XML")?;
                if let Some(parent) = stack.last_mut() {
                    parent.children.push(element);
                } else {
                    ensure!(root.replace(element).is_none(), "Multiple BnF XML roots");
                }
            }
            _ => {}
        }
    }
    root.context("Missing BnF XML root")
}

fn parse(bytes: &[u8]) -> Result<(Vec<Edition>, bool, bool)> {
    let root = document(bytes)?;
    ensure!(
        root.named(SRU, "searchRetrieveResponse"),
        "Unexpected BnF SRU response"
    );
    ensure!(
        root.child(SRU, "diagnostics").is_none(),
        "BnF returned SRU diagnostics"
    );
    let count = root.value(SRU, "numberOfRecords", 20).parse::<u64>()?;
    let mut skipped = false;
    let mut seen = HashSet::new();
    let mut editions = Vec::new();
    let records = root.child(SRU, "records");
    let entries = || {
        records
            .into_iter()
            .flat_map(|records| records.children(SRU, "record"))
    };
    let returned = entries().take(MAX_RECORDS + 1).count();
    for record in entries().take(MAX_RECORDS) {
        if let Some(edition) = edition(record) {
            if seen.insert(edition.ark.clone()) {
                editions.push(edition);
            } else {
                skipped = true;
            }
        } else {
            skipped = true;
        }
    }
    ensure!(
        count == 0 || !editions.is_empty(),
        "BnF did not return usable edition records"
    );
    ensure!(
        count >= editions.len() as u64,
        "Inconsistent BnF record count"
    );
    skipped |= (returned as u64) < count.min(MAX_RECORDS as u64);
    Ok((
        editions,
        skipped,
        count > MAX_RECORDS as u64 || returned > MAX_RECORDS,
    ))
}

fn ark(value: &str) -> Option<&str> {
    let suffix = value.strip_prefix("ark:/12148/cb")?;
    let bytes = suffix.as_bytes();
    (bytes.len() == 9
        && bytes[..8].iter().all(u8::is_ascii_digit)
        && bytes[8].is_ascii_alphanumeric())
    .then_some(value)
}

fn structured_author(marc: &Element) -> String {
    let names = |uncredited| {
        let mut names = Vec::new();
        for tag in ["700", "701", "702"] {
            for field in marc.marc_fields(tag) {
                let mut roles = field.subfields("4", 32);
                let author = if uncredited {
                    tag == "702"
                        && field
                            .children(&field.ns, "subfield")
                            .all(|sub| sub.attr("code") != "4")
                } else {
                    roles.any(|role| role == "070")
                };
                let surname = field.sub("a", 256);
                let given = field.sub("b", 255);
                if author && !surname.is_empty() {
                    let name = if given.is_empty() {
                        surname.to_owned()
                    } else {
                        format!("{given} {surname}")
                    };
                    if !names.contains(&name) {
                        names.push(name);
                    }
                }
            }
        }
        names
    };
    let mut authors = names(false);
    if authors.is_empty() {
        let fallback = names(true);
        if fallback.len() == 1 {
            authors = fallback;
        }
    }
    let authors = authors.join(", ");
    meaningful(&authors, 512).unwrap_or_default().to_owned()
}

fn series_number(value: &str) -> &str {
    if volume_key(value).is_some() {
        return value;
    }
    let Some((label, number)) = value.split_once(char::is_whitespace) else {
        return "";
    };
    let number = number.trim();
    if ["tome", "t.", "volume", "vol.", "vol"]
        .iter()
        .any(|prefix| label.eq_ignore_ascii_case(prefix))
        && volume_key(number).is_some()
    {
        number
    } else {
        ""
    }
}

fn structured_format(marc: &Element) -> &'static str {
    let code = |tag, scheme| {
        let mut codes = marc
            .marc_fields(tag)
            .filter(|f| f.sub("2", 32) == scheme)
            .flat_map(|f| f.subfields("c", 32));
        let first = codes.next().unwrap_or_default();
        if codes.all(|value| value == first) {
            first
        } else {
            ""
        }
    };
    match (code("181", "rdacontent"), code("182", "rdamedia")) {
        ("txt", "n") => "Texte",
        ("txt", "c") => "Texte électronique",
        ("spw", "s") => "Parole énoncée (audio)",
        _ => "",
    }
}

fn edition(record: &Element) -> Option<Edition> {
    let schema = record.value(SRU, "recordSchema", 32);
    if !schema.eq_ignore_ascii_case("unimarcxchange") && !schema.eq_ignore_ascii_case("marcxchange")
    {
        return None;
    }
    let data = record.child(SRU, "recordData")?;
    let marc = data.children.iter().find(|e| {
        e.name == "record"
            && matches!(
                e.ns.as_str(),
                "info:lc/xmlns/marcxchange-v1" | "info:lc/xmlns/marcxchange-v2"
            )
            && e.attr("format").eq_ignore_ascii_case("UNIMARC")
            && e.attr("type").eq_ignore_ascii_case("bibliographic")
    })?;
    let ark = ark(record.value(SRU, "recordIdentifier", 96)).or_else(|| ark(marc.attr("id")))?;
    let title = marc
        .marc_fields("200")
        .find(|f| !f.sub("a", 512).is_empty())?;
    let name = [
        title.sub("a", 512),
        title.sub("h", 128),
        title.sub("i", 512),
    ]
    .into_iter()
    .filter(|s| !s.is_empty())
    .collect::<Vec<_>>()
    .join(" · ");
    let language = |code| {
        let mut codes = marc
            .marc_fields("101")
            .flat_map(|f| f.subfields(code, 32))
            .map(|s| {
                if valid_language(s) {
                    canonical_language(s)
                } else {
                    ""
                }
            });
        let first = codes.next().unwrap_or_default();
        if codes.all(|s| s == first) {
            first.to_owned()
        } else {
            String::new()
        }
    };
    let publication = marc
        .marc_fields("214")
        .find(|f| f.attr("ind2") == "0")
        .or_else(|| marc.marc_fields("210").next());
    let mut series_records = marc
        .marc_fields("461")
        .map(|f| (f.sub("t", 512), f.sub("v", 64)))
        .chain(
            marc.marc_fields("225")
                .map(|f| (f.sub("a", 512), f.sub("v", 64))),
        )
        .filter(|(series, _)| !series.is_empty());
    let (mut series, mut volume) = series_records.next().unwrap_or_default();
    if !Metadata::valid_series_or_volume(series) {
        (series, volume) = ("", "");
    }
    let mut conflicting_volume = false;
    for (other_series, other_volume) in series_records {
        if other_series != series {
            (series, volume) = ("", "");
            break;
        }
        if volume.is_empty() {
            volume = other_volume;
        } else if !other_volume.is_empty()
            && volume_key(series_number(volume)) != volume_key(series_number(other_volume))
        {
            conflicting_volume = true;
        }
    }
    volume = if conflicting_volume {
        ""
    } else {
        series_number(volume)
    };
    let cover_id = marc.marc_fields("856").find_map(|f| {
        let label = f.sub("b", 128).to_lowercase().replace('è', "e");
        let value = f.sub("u", 20);
        (label == "premiere de couverture" && value.bytes().all(|b| b.is_ascii_digit()))
            .then(|| value.parse::<u64>().ok().filter(|&id| id > 0))
            .flatten()
    });
    let updated = marc
        .marc_fields("801")
        .filter(|f| f.attr("ind2") == "3" || f.attr("ind2") == "2")
        .map(|f| f.sub("c", 64))
        .chain(
            marc.children(&marc.ns, "controlfield")
                .filter(|f| f.attr("tag") == "005")
                .map(|e| e.text(64)),
        )
        .filter_map(|s| s.get(..8))
        .filter(|s| s.bytes().all(|b| b.is_ascii_digit()))
        .max()
        .map(|s| format!("{}-{}-{}", &s[..4], &s[4..6], &s[6..8]));
    Some(Edition {
        ark: ark.to_owned(),
        metadata: Metadata {
            title: name,
            author: if title.sub("f", 512).is_empty() {
                structured_author(marc)
            } else {
                title.sub("f", 512).to_owned()
            },
            series: series.to_owned(),
            volume: volume.to_owned(),
            description: marc
                .marc_fields("330")
                .map(|f| f.sub("a", 32_768))
                .find(|s| !s.is_empty())
                .unwrap_or_default()
                .to_owned(),
            publisher: publication.map_or("", |f| f.sub("c", 512)).to_owned(),
            date: publication.map_or("", |f| f.sub("d", 128)).to_owned(),
            book_language: language("a"),
            ..Metadata::default()
        },
        original_language: language("c"),
        format: if title.sub("b", 128).is_empty() {
            structured_format(marc).to_owned()
        } else {
            title.sub("b", 128).to_owned()
        },
        cover_id,
        updated,
        retrieved: super::utc_date(std::time::SystemTime::now()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn response(payload: &str, count: u64) -> String {
        format!(
            r#"<s:searchRetrieveResponse xmlns:s="{SRU}" xmlns:m="info:lc/xmlns/marcxchange-v2">
          <s:numberOfRecords>{count}</s:numberOfRecords>{payload}</s:searchRetrieveResponse>"#
        )
    }

    fn record(id: &str, fields: &str) -> String {
        format!(
            r#"<s:record><s:recordSchema>marcxchange</s:recordSchema>
          <s:recordData><m:record id="ark:/12148/cb{id}" format="UNIMARC" type="Bibliographic">
            {fields}
          </m:record></s:recordData><s:recordIdentifier>ark:/12148/cb{id}</s:recordIdentifier>
          </s:record>"#
        )
    }

    fn field(tag: &str, ind2: &str, fields: &[(&str, &str)]) -> String {
        let subs = fields
            .iter()
            .map(|(code, value)| format!(r#"<m:subfield code="{code}">{value}</m:subfield>"#))
            .collect::<String>();
        format!(r#"<m:datafield tag="{tag}" ind2="{ind2}">{subs}</m:datafield>"#)
    }

    #[test]
    fn edition_records_use_structured_language_volume_publication_and_cover() {
        let print = [
            field(
                "200",
                " ",
                &[
                    ("a", "Synthetic &amp; Bound"),
                    ("h", "Part 99"),
                    ("b", "Texte imprimé"),
                    ("f", "A. Example"),
                ],
            ),
            field("101", " ", &[("a", "fre"), ("a", "fra"), ("c", "eng")]),
            field("214", "3", &[("c", "Synthetic Printer"), ("d", "2024")]),
            field("214", "0", &[("c", "Synthetic Publisher"), ("d", "2023")]),
            field("461", " ", &[("t", "Example Series"), ("v", "01.50")]),
            field("330", " ", &[("a", "A synthetic summary.")]),
            field(
                "856",
                " ",
                &[("b", "Quatrième de couverture"), ("u", "123")],
            ),
            field("856", " ", &[("b", "Première de couverture"), ("u", "456")]),
            field("801", "2", &[("b", "FRBNF"), ("c", "20240108")]),
        ]
        .concat();
        let audio = [
            field(
                "200",
                " ",
                &[
                    ("a", "Synthetic &amp; Bound"),
                    ("b", "Enregistrement sonore"),
                ],
            ),
            field("101", " ", &[("c", "fre")]),
            field("214", "3", &[("c", "Synthetic Printer")]),
            field(
                "856",
                " ",
                &[
                    ("b", "Premiere de couverture"),
                    ("u", "https://example.invalid/456"),
                ],
            ),
        ]
        .concat();
        let content = format!(
            "<s:records>{}{}</s:records>",
            record("00000001x", &print),
            record("00000002x", &audio)
        );
        let (rows, partial, truncated) = parse(response(&content, 2).as_bytes()).unwrap();
        assert!(!partial);
        assert!(!truncated);
        assert_eq!(rows.len(), 2);
        let print = &rows[0];
        let audio = &rows[1];
        assert_eq!(print.metadata.title, "Synthetic & Bound · Part 99");
        assert_eq!(print.metadata.book_language, "fra");
        assert_eq!(print.original_language, "eng");
        assert_eq!(print.metadata.series, "Example Series");
        assert_eq!(print.metadata.volume, "01.50");
        assert_eq!(print.metadata.publisher, "Synthetic Publisher");
        assert_eq!(print.metadata.date, "2023");
        assert_eq!(print.metadata.author, "A. Example");
        assert_eq!(print.metadata.description, "A synthetic summary.");
        assert_eq!(print.format, "Texte imprimé");
        assert_eq!(print.cover_id, Some(456));
        assert_eq!(print.updated.as_deref(), Some("2024-01-08"));
        assert!(print.metadata.narrator.is_empty());
        assert_eq!(audio.format, "Enregistrement sonore");
        assert_eq!(audio.original_language, "fra");
        assert!(audio.metadata.book_language.is_empty());
        assert!(audio.metadata.volume.is_empty());
        assert!(audio.metadata.publisher.is_empty());
        assert_eq!(audio.cover_id, None);
        let cover = cover_url(456).unwrap();
        assert_eq!(cover.host_str(), Some(HOST));
        assert_eq!(cover.path(), COVER_PATH);
        assert_eq!(
            cover.query_pairs().find(|(k, _)| k == "idImage").unwrap().1,
            "456"
        );
    }

    #[test]
    fn alternate_structured_fields_exclude_translators_and_ambiguous_values() {
        let row = |fields: &[String]| {
            let payload = format!(
                "<s:records>{}</s:records>",
                record("00000101x", &fields.join(""))
            );
            parse(response(&payload, 1).as_bytes()).unwrap().0.remove(0)
        };
        let mut fields = vec![
            field("200", " ", &[("a", "Synthetic Tome")]),
            field("702", " ", &[("a", "Example"), ("b", "Ada")]),
            field("702", " ", &[("a", "Translator"), ("4", "730")]),
            field(
                "225",
                " ",
                &[("a", "Synthetic Collection"), ("v", "Tome 5")],
            ),
            field("181", "0", &[("a", "i")]),
            field("181", " ", &[("c", "txt"), ("2", "rdacontent")]),
            field("182", " ", &[("c", "n"), ("2", "rdamedia")]),
        ];
        let alternate = row(&fields);
        assert_eq!(alternate.metadata.author, "Ada Example");
        assert_eq!(alternate.metadata.series, "Synthetic Collection");
        assert_eq!(alternate.metadata.volume, "5");
        assert_eq!(alternate.format, "Texte");
        assert!(alternate.updated.is_none());

        fields[1] = field("702", " ", &[("a", "Translator"), ("4", "730")]);
        assert!(row(&fields).metadata.author.is_empty());
        for tag in ["700", "701", "702"] {
            fields[1] = field(tag, " ", &[("a", "Writer"), ("b", "Sam"), ("4", "070")]);
            assert_eq!(row(&fields).metadata.author, "Sam Writer");
        }
        fields[5] = field("181", " ", &[("c", "spw"), ("2", "rdacontent")]);
        fields[6] = field("182", " ", &[("c", "s"), ("2", "rdamedia")]);
        assert_eq!(row(&fields).format, "Parole énoncée (audio)");

        fields.push(field(
            "461",
            " ",
            &[("t", "Synthetic Collection"), ("v", "6")],
        ));
        fields.push(field("182", " ", &[("c", "n"), ("2", "rdamedia")]));
        let ambiguous = row(&fields);
        assert_eq!(ambiguous.metadata.series, "Synthetic Collection");
        assert!(ambiguous.metadata.volume.is_empty());
        assert!(ambiguous.format.is_empty());
        fields.push(field(
            "225",
            " ",
            &[("a", "Different Collection"), ("v", "5")],
        ));
        assert!(row(&fields).metadata.series.is_empty());
    }

    #[test]
    fn reported_count_distinguishes_truncation_from_short_responses() {
        let payload = format!(
            "<s:records>{}</s:records>",
            record("00000101x", &field("200", " ", &[("a", "Synthetic")]))
        );
        for (total, partial, truncated) in [(1, false, false), (2, true, false), (41, true, true)] {
            let (rows, actual_partial, actual_truncated) =
                parse(response(&payload, total).as_bytes()).unwrap();
            assert_eq!(rows.len(), 1);
            assert_eq!((actual_partial, actual_truncated), (partial, truncated));
        }
    }

    #[test]
    fn rejects_dtd_wrong_xml_and_sru_errors_without_reporting_no_matches() {
        assert!(parse(response("", 0).as_bytes()).unwrap().0.is_empty());
        for body in [
            "<html/>".into(),
            response("<s:diagnostics/>", 0),
            response("", 1),
            format!(
                "<!DOCTYPE x [<!ENTITY x SYSTEM 'file:///secret'>]>{}",
                response("", 0)
            ),
            response(&format!("{}{}", "<x>".repeat(40), "</x>".repeat(40)), 0),
            response("<s:records><s:record/></s:records>", 1),
        ] {
            assert!(parse(body.as_bytes()).is_err());
        }
    }

    #[test]
    fn sru_query_keeps_user_text_in_quoted_operands() {
        let url = search_url(r#"Bound " or anything=*"#, "A. Example").unwrap();
        let cql = url
            .query_pairs()
            .find(|(name, _)| name == "query")
            .unwrap()
            .1;
        assert_eq!(
            cql,
            r#"(bib.title all "Bound \" or anything=\*") and (bib.author all "A. Example")"#
        );
    }
}
