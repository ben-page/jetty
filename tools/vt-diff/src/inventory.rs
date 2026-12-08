//! The VT engine inventory: the rows of its `| Key |` tables, with the tier each one belongs to.

use std::collections::HashSet;

use crate::Error;

/// The inventory document, compiled in.
pub const INVENTORY: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../docs/superpowers/specs/2026-12-07-vt-engine-inventory.md"
));

/// When Jetty needs a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tier {
    /// Needed for the first release.
    V1,
    /// Needed by a v2 feature.
    V2,
    /// Needed later.
    V3,
    /// Not wanted.
    Wont,
}

/// One row of a `| Key |` table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// The text of the nearest preceding `## ` heading.
    pub family: String,
    /// The first cell, trimmed, exactly as written (backticks kept).
    pub key: String,
    /// The tier cell.
    pub tier: Tier,
}

/// Splits a table line into trimmed cells on `|` not preceded by `\`.
fn cells(line: &str) -> Vec<&str> {
    let line = line.trim();
    let line = line.strip_prefix('|').unwrap_or(line);
    let line = line.strip_suffix('|').unwrap_or(line);
    let mut out = Vec::new();
    let mut start = 0;
    let mut prev = '\0';
    for (i, c) in line.char_indices() {
        if c == '|' && prev != '\\' {
            out.push(line[start..i].trim());
            start = i + 1;
        }
        prev = c;
    }
    out.push(line[start..].trim());
    out
}

fn tier(cell: &str, line_no: usize) -> Result<Tier, Error> {
    match cell {
        "v1" => Ok(Tier::V1),
        "v2" => Ok(Tier::V2),
        "v3" => Ok(Tier::V3),
        "won't" => Ok(Tier::Wont),
        other => Err(Error::Inventory(format!(
            "line {line_no}: unknown tier {other:?}"
        ))),
    }
}

/// Reads every row of every table whose header row starts with `| Key |`.
///
/// # Errors
///
/// [`Error::Inventory`] for a row without a tier cell, a tier other than `v1`, `v2`, `v3` or
/// `won't`, or a key that appears twice.
pub fn parse(markdown: &str) -> Result<Vec<Row>, Error> {
    let mut rows = Vec::new();
    let mut seen = HashSet::new();
    let mut family = String::new();
    let mut in_table = false;
    for (i, line) in markdown.lines().enumerate() {
        let line_no = i + 1;
        if let Some(heading) = line.strip_prefix("## ") {
            heading.trim().clone_into(&mut family);
            in_table = false;
        } else if line.starts_with("| Key |") {
            in_table = true;
        } else if !line.trim_start().starts_with('|') {
            in_table = false;
        } else if in_table && !line.starts_with("|---") {
            let cells = cells(line);
            let Some(tier_cell) = cells.get(5) else {
                return Err(Error::Inventory(format!(
                    "line {line_no}: row has no tier cell"
                )));
            };
            let tier = tier(tier_cell, line_no)?;
            let key = cells[0].to_owned();
            if !seen.insert(key.clone()) {
                return Err(Error::Inventory(format!(
                    "line {line_no}: duplicate key {key}"
                )));
            }
            rows.push(Row {
                family: family.clone(),
                key,
                tier,
            });
        }
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEAD: &str = "| Key | Name | rio | ala | xterm common? | Tier | Notes |\n|---|---|---|---|---|---|---|\n";

    #[test]
    fn reads_key_tables_only() {
        let md = "## Counts\n| Family | v1 |\n|---|---|\n| X | 1 |\n\n## CSI sequences\n\
                  | Key | Name | rio | ala | xterm common? | Tier | Notes |\n|---|---|---|---|---|---|---|\n\
                  | `CSI 1 J` | ED erase above | P | P | rare | v1 | note |\n";
        let rows = parse(md).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].family, "CSI sequences");
        assert_eq!(rows[0].key, "`CSI 1 J`");
        assert_eq!(rows[0].tier, Tier::V1);
    }

    #[test]
    fn escaped_pipe_stays_in_the_key() {
        let md = "## Replies\n| Key | Name | rio | ala | xterm common? | Tier | Notes |\n|---|---|---|---|---|---|---|\n\
                  | `CSI < Pb ; Px ; Py M\\|m` | SGR mouse | I | I | yes | v1 | |\n";
        assert_eq!(parse(md).unwrap()[0].key, "`CSI < Pb ; Px ; Py M\\|m`");
    }

    #[test]
    fn bad_tier_and_duplicate_keys_are_errors() {
        let bad = format!("## A\n{HEAD}| `X` | n | Y | Y | yes | maybe | |\n");
        let err = parse(&bad).unwrap_err().to_string();
        assert!(err.contains("line 4") && err.contains("maybe"), "{err}");
        let dup = format!(
            "## A\n{HEAD}| `X` | n | Y | Y | yes | v1 | |\n| `X` | n | Y | Y | yes | v2 | |\n"
        );
        let err = parse(&dup).unwrap_err().to_string();
        assert!(err.contains("duplicate") && err.contains("`X`"), "{err}");
    }

    #[test]
    fn the_real_inventory_agrees_with_its_counts_table() {
        let rows = parse(INVENTORY).unwrap();
        let total = INVENTORY
            .lines()
            .find(|l| l.starts_with("| **Total**"))
            .unwrap();
        let nums: Vec<usize> = cells(total)[1..]
            .iter()
            .map(|c| c.trim_matches('*').parse().unwrap())
            .collect();
        let count = |t: Tier| rows.iter().filter(|r| r.tier == t).count();
        assert_eq!(
            [
                count(Tier::V1),
                count(Tier::V2),
                count(Tier::V3),
                count(Tier::Wont),
                rows.len()
            ],
            [nums[0], nums[1], nums[2], nums[3], nums[4]]
        );
    }
}
