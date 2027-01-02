use super::{nntp::Client, nzb, reader::Reader};
use anyhow::{Context, Result, bail};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{fs, io::Write, path::PathBuf, time::Instant};

pub(super) fn range_command<'a>(args: &'a [&'a str]) -> Option<(&'a str, &'a str, &'a [&'a str])> {
    match args {
        ["hash", file, providers, _, ..] | ["bench", file, providers, ..] => Some((file, providers, &args[3..])),
        _ => None,
    }
}

pub async fn run(args: &[String]) -> Result<()> {
    let start = Instant::now();
    let args = args.iter().map(String::as_str).collect::<Vec<_>>();
    if let [cmd @ ("par2-check" | "par2-repair"), file, providers, needle, rest @ ..] = args.as_slice() {
        let (params, reference) = match rest {
            [args @ .., "--reference", path] => (args, Some(*path)),
            _ => (rest, None),
        };
        let repair = match (*cmd, params) {
            ("par2-check", []) => None,
            ("par2-repair", [index, out]) => Some((index.parse()?, *out)),
            _ => bail!("expected par2-check NZB PROVIDERS SUBSTR or par2-repair NZB PROVIDERS SUBSTR INDEX OUT [--reference FILE]"),
        };
        let nzb = nzb::parse(&fs::read_to_string(file)?)?;
        let client = Client::new(&fs::read_to_string(providers)?)?;
        println!("{}", super::par2::run(&nzb, &client, needle, repair, reference).await?);
        return Ok(());
    }
    if let Some((file, providers, ranges)) = range_command(&args) {
        let nzb = nzb::parse(&fs::read_to_string(file)?)?;
        let mut reader = Reader::new(&nzb, Client::new(&fs::read_to_string(providers)?)?);
        println!("{}", bench(&mut reader, ranges, start).await?);
        return Ok(());
    }
    let (file, providers, range) = match args.as_slice() {
        ["probe", file] => {
            let p = std::env::var_os("USENET_POC_PROVIDERS").map(PathBuf::from);
            (*file, p.or_else(|| PathBuf::from("providers.toml").is_file().then(|| "providers.toml".into())), None)
        }
        ["info", file, p] => (*file, Some((*p).into()), None),
        ["read", file, p, o, l, out] => (*file, Some((*p).into()), Some((o.parse::<u64>()?, l.parse::<u64>()?, *out))),
        _ => bail!(
            "usage: mm usenet-poc probe NZB | info NZB PROVIDERS | read NZB PROVIDERS OFFSET LENGTH OUT | bench NZB PROVIDERS [OFFSET:LENGTH ...] | hash NZB PROVIDERS OFFSET:LENGTH ... | par2-check NZB PROVIDERS SUBSTR [--reference FILE] | par2-repair NZB PROVIDERS SUBSTR INDEX OUT [--reference FILE]"
        ),
    };
    let nzb = nzb::parse(&fs::read_to_string(file)?)?;
    let files = &nzb.files;
    let mut direct = files.iter().filter(|f| f.kind() == "video");
    let single = direct.next().filter(|_| direct.next().is_none() && !files.iter().any(|f| matches!(f.kind(), "rar" | "7z")));
    let mut report = json!({
        "classification": files.iter().map(|f| json!({"name": f.name(), "kind": f.kind()})).collect::<Vec<_>>(),
        "rar_parts": files.iter().filter(|f| f.kind()=="rar").count(),
        "7z_parts": files.iter().filter(|f| f.kind()=="7z").count(),
        "segments": files.iter().map(|f| f.segments.list.len()).sum::<usize>(),
        "has_par2": files.iter().any(|f| f.kind()=="par2"),
        "video_name": single.map(|f| f.name()),
        "size": null,
        "mapped": false
    });
    if let Some(path) = providers {
        let mut reader = Reader::new(&nzb, Client::new(&fs::read_to_string(path)?)?);
        let video = reader.prepare().await?;
        if let Some((offset, length, out)) = range {
            let mut first = None;
            let mut digest = Sha256::new();
            let mut target = fs::OpenOptions::new().write(true).create_new(true).open(out)?;
            let result = reader
                .read(&video, offset, length, |chunk| {
                    first.get_or_insert_with(|| start.elapsed().as_millis());
                    target.write_all(chunk)?;
                    digest.update(chunk);
                    Ok(())
                })
                .await
                .and_then(|_| Ok(target.flush()?));
            if let Err(err) = result {
                drop(target);
                let _ = fs::remove_file(out);
                return Err(err);
            }
            report = json!({
                "bytes": length, "sha256":hex::encode(digest.finalize()),
                "ttfb_ms": first,
                "total_ms": start.elapsed().as_millis(),
                "segments_fetched": reader.fetched,
                "providers_used": reader.providers
            });
        } else {
            report["mapped"] = json!(true);
            if !reader.recovered.is_empty() {
                report["recovered_names"] = json!(reader.recovered);
            }
            report["video_name"] = json!(video.name);
            report["size"] = json!(video.size);
        }
    }
    println!("{report}");
    Ok(())
}

pub(super) async fn bench(reader: &mut Reader<&nzb::Nzb>, ranges: &[&str], start: Instant) -> Result<serde_json::Value> {
    let prepare = Instant::now();
    let video = reader.prepare().await?;
    let prepare_ms = prepare.elapsed().as_millis();
    let prepare_fetched = reader.fetched;
    let requests = if ranges.is_empty() {
        let mid = video.size / 2;
        let middle = (mid, (video.size - mid).min(262144));
        vec![(0, video.size.min(262144)), middle, middle]
    } else {
        ranges
            .iter()
            .map(|s| {
                let (offset, length) = s.split_once(':').context("expected OFFSET:LENGTH")?;
                Ok((offset.parse()?, length.parse()?))
            })
            .collect::<Result<Vec<_>>>()?
    };
    let mut reads = Vec::new();
    for (offset, length) in requests {
        let before = reader.fetched;
        reader.providers.clear();
        let now = Instant::now();
        let mut first = None;
        let mut digest = Sha256::new();
        reader
            .read(&video, offset, length, |chunk| {
                first.get_or_insert_with(|| now.elapsed().as_millis());
                digest.update(chunk);
                Ok(())
            })
            .await?;
        reads.push(json!({
            "offset": offset, "length": length, "ttfb_ms": first,
            "total_ms": now.elapsed().as_millis(),
            "sha256":hex::encode(digest.finalize()), "from_cache": reader.fetched == before,
            "segments_fetched": reader.fetched - before,
            "providers_used": reader.providers
        }));
    }
    Ok(json!({"prepare_ms":prepare_ms, "prepare_segments_fetched":prepare_fetched,
        "reads":reads, "total_ms":start.elapsed().as_millis()}))
}
