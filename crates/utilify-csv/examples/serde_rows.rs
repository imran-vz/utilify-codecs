//! Deserializes rows into structs (borrowing from the input), computes a
//! total, and serializes a summary.
//!
//! `cargo run --example serde_rows --features serde`

use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
struct Sale<'a> {
    region: &'a str,
    amount: f64,
    note: Option<&'a str>,
}

#[derive(Serialize)]
struct Total<'a> {
    region: &'a str,
    amount: f64,
    sales: usize,
}

fn main() -> Result<(), utilify_csv::Error> {
    let text = "region,amount,note\r\nnorth,12.5,\r\nsouth,3,\"late, again\"\r\nnorth,7.25,\r\n";
    let sales: Vec<Sale> = utilify_csv::from_str(text)?;
    let mut totals: Vec<Total> = Vec::new();
    for s in &sales {
        if let Some(note) = s.note {
            eprintln!("{}: {note}", s.region);
        }
        match totals.iter_mut().find(|t| t.region == s.region) {
            Some(t) => {
                t.amount += s.amount;
                t.sales += 1;
            }
            None => totals.push(Total {
                region: s.region,
                amount: s.amount,
                sales: 1,
            }),
        }
    }
    print!("{}", utilify_csv::to_string(&totals)?);
    Ok(())
}
