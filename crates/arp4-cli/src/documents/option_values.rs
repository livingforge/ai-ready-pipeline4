//! The values the options of the editing commands take: cells and colors in
//! the forms people write them, brought to the one an operation records, and
//! texts and numbers held to what the contract takes of them. A value read
//! by none is refused as the command line is read, with the option's name.
use crate::{data::validate_member, excel};
use serde_json::{Value, json};

/// A cell, as `B5`; `b5` and `$B$5` are the same cell.
pub fn cell(text: &str) -> Result<String, String> {
    let plain = text.trim().replace('$', "").to_ascii_uppercase();
    match excel::coordinate(&plain) {
        Ok(_) => Ok(plain),
        Err(_) => Err("takes a cell of the sheet such as B5, without the sheet's name".into()),
    }
}

/// A range of cells, as `B5:F8` or `B5`, its corners given in any order and
/// written as [`cell`] reads them.
pub fn cells(text: &str) -> Result<String, String> {
    let read = || -> anyhow::Result<String> {
        let plain = text.trim().replace('$', "").to_ascii_uppercase();
        let Some((start, end)) = plain.split_once(':') else {
            excel::coordinate(&plain)?;
            return Ok(plain);
        };
        let (a, b) = (excel::coordinate(start)?, excel::coordinate(end)?);
        Ok(format!(
            "{}{}:{}{}",
            excel::column_name(a.0.min(b.0))?,
            a.1.min(b.1),
            excel::column_name(a.0.max(b.0))?,
            a.1.max(b.1)
        ))
    };
    read().map_err(|_| {
        "takes cells such as B5 or B5:F8, without the sheet's name; whole columns or rows are given as the range from their first to their last cell in use".into()
    })
}

/// A color as `RRGGBB` in capitals, as Excel writes it, else the form it has.
pub(super) fn color(text: &str) -> Result<String, String> {
    let upper = text.trim_start_matches('#').to_ascii_uppercase();
    if upper.len() == 6 && upper.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(upper)
    } else {
        Err("a color as RRGGBB, such as D9D9D9".into())
    }
}

/// The color of an option that takes no other word.
pub fn only_color(text: &str) -> Result<String, String> {
    color(text).map_err(|form| format!("takes {form}"))
}

/// The color of an option that also takes `none`.
pub fn color_or_none(text: &str) -> Result<String, String> {
    if text == "none" {
        return Ok(text.to_owned());
    }
    color(text).map_err(|form| format!("takes {form}, or none"))
}

/// A number, one JSON can hold.
fn finite(text: &str) -> Result<f64, String> {
    text.trim()
        .parse::<f64>()
        .ok()
        .filter(|number| number.is_finite())
        .ok_or_else(|| "takes a number".into())
}

/// A number the contract takes as the member `member` of an operation of
/// `kind`.
pub fn number(
    kind: &'static str,
    member: &'static str,
) -> impl Fn(&str) -> Result<f64, String> + Clone + Send + Sync + 'static {
    move |text| {
        let number = finite(text)?;
        validate_member(kind, member, &json!(number))?;
        Ok(number)
    }
}

/// A text the contract takes as the member `member` of an operation of
/// `kind`.
pub fn text(
    kind: &'static str,
    member: &'static str,
) -> impl Fn(&str) -> Result<String, String> + Clone + Send + Sync + 'static {
    move |text| {
        validate_member(kind, member, &json!(text))?;
        Ok(text.to_owned())
    }
}

/// A number format code the contract takes as the member `member` of an
/// operation of `kind`, and Excel reads.
pub fn number_format(
    kind: &'static str,
    member: &'static str,
) -> impl Fn(&str) -> Result<String, String> + Clone + Send + Sync + 'static {
    let taken = text(kind, member);
    move |text| {
        let code = taken(text)?;
        excel::number_format::check(&code).map_err(|error| format!("{error:#}"))?;
        Ok(code)
    }
}

/// The height of rows: points, or `auto`.
pub fn row_height(text: &str) -> Result<Value, String> {
    if text == "auto" {
        return Ok(json!(text));
    }
    let height = json!(finite(text).map_err(|_| "takes points or auto")?);
    validate_member("format_cells", "row_height", &height)?;
    Ok(height)
}

/// A line of `--border` (`edges:style[:RRGGBB]`) as format_cells records it.
pub fn border(text: &str) -> Result<Value, String> {
    const FORM: &str = "takes edges:style[:RRGGBB], such as outline:thin";
    const EDGES: [&str; 9] = [
        "all",
        "outline",
        "inside",
        "horizontal",
        "vertical",
        "top",
        "bottom",
        "left",
        "right",
    ];
    const STYLES: [&str; 14] = [
        "none",
        "thin",
        "medium",
        "thick",
        "dashed",
        "dotted",
        "double",
        "hair",
        "mediumDashed",
        "dashDot",
        "mediumDashDot",
        "dashDotDot",
        "mediumDashDotDot",
        "slantDashDot",
    ];
    let mut parts = text.split(':');
    let (Some(edges), Some(style)) = (parts.next(), parts.next()) else {
        return Err(FORM.into());
    };
    if !EDGES.contains(&edges) {
        return Err(format!("edges {edges} must be one of {}", EDGES.join(", ")));
    }
    if !STYLES.contains(&style) {
        return Err(format!(
            "style {style} must be one of {}",
            STYLES.join(", ")
        ));
    }
    let mut line = json!({"edges":edges,"style":style});
    if let Some(color_text) = parts.next() {
        line["color"] =
            json!(color(color_text).map_err(|form| format!("takes {form}, after the style"))?);
    }
    if parts.next().is_some() {
        return Err(FORM.into());
    }
    Ok(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells_are_read_as_people_write_them() {
        for (written, cell_read) in [("B5", "B5"), ("$b$5", "B5"), (" xfd1048576 ", "XFD1048576")] {
            assert_eq!(cell(written).unwrap(), cell_read);
            assert_eq!(cells(written).unwrap(), cell_read);
        }
        for (written, read) in [("$A$1:c3", "A1:C3"), ("C3:A7", "A3:C7"), ("B2:B2", "B2:B2")] {
            assert_eq!(cells(written).unwrap(), read);
            assert!(cell(written).unwrap_err().contains("such as B5"));
        }
        for wrong in [
            "",
            "A:A",
            "4:5",
            "概要!A1",
            "ZZ",
            "ZZZZ1",
            "A0",
            "A1048577",
            "A1:",
            "A1:B2:C3",
        ] {
            assert!(cells(wrong).unwrap_err().contains("B5:F8"), "{wrong}");
            assert!(cell(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn numbers_and_texts_are_held_to_the_contract() {
        let width = number("format_cells", "column_width");
        assert_eq!(width("12.5"), Ok(12.5));
        assert!(width("256").unwrap_err().contains("maximum of 255"));
        for wrong in ["NaN", "inf", "広い", ""] {
            assert_eq!(width(wrong), Err("takes a number".into()));
        }
        assert_eq!(row_height("auto").unwrap(), "auto");
        assert_eq!(row_height("24.5").unwrap(), 24.5);
        assert!(row_height("409").is_ok());
        assert!(row_height("409.5").unwrap_err().contains("409"));
        assert!(row_height("0").is_err());
        assert!(row_height("高い").unwrap_err().contains("points or auto"));
        let title = text("set_validation", "rule/prompt_title");
        assert!(title(&"長".repeat(32)).is_ok());
        assert!(
            title(&"長".repeat(33))
                .unwrap_err()
                .contains("32 characters")
        );
        let code = number_format("format_cells", "number_format");
        assert_eq!(code("yyyy/mm/dd").unwrap(), "yyyy/mm/dd");
        assert!(code("yyyy\"年").unwrap_err().contains("does not close"));
        assert!(code("").is_err());
        for wrong in ["", "FFF", "FF00FF00", "GGGGGG", "赤"] {
            assert!(color(wrong).unwrap_err().contains("RRGGBB"), "{wrong}");
        }
        assert_eq!(color_or_none("#ffc7ce").unwrap(), "FFC7CE");
        assert_eq!(color_or_none("none").unwrap(), "none");
        assert!(only_color("none").is_err());
    }

    #[test]
    fn a_border_gives_edges_a_style_and_maybe_a_color() {
        assert_eq!(
            border("outline:thin").unwrap(),
            json!({"edges":"outline","style":"thin"})
        );
        assert_eq!(
            border("top:mediumDashed:ff0000").unwrap(),
            json!({"edges":"top","style":"mediumDashed","color":"FF0000"})
        );
        for (wrong, says) in [
            ("thin", "takes edges:style[:RRGGBB], such as"),
            ("around:thin", "edges around must be one of"),
            ("all:wavy", "style wavy must be one of"),
            ("all:thin:red", "takes a color as RRGGBB"),
            ("all:thin:FF0000:x", "takes edges:style[:RRGGBB]"),
        ] {
            assert!(border(wrong).unwrap_err().contains(says), "{wrong}");
        }
    }
}
