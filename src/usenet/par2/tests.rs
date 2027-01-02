use super::*;
use crate::usenet::{
    nzb,
    tests::{article, server},
};
use std::collections::HashMap;

const DATA: &[u8] = b"four slices with odd ending!!";
const SIZE: usize = 8;
fn slices() -> Vec<Vec<u8>> {
    DATA.chunks(SIZE)
        .map(|p| {
            let mut b = p.to_vec();
            b.resize(SIZE, 0);
            b
        })
        .collect()
}
fn packet(kind: &Id, body: &[u8]) -> Vec<u8> {
    let mut p = vec![0; 32];
    p[..8].copy_from_slice(MAGIC);
    p.extend([1; 16]);
    p.extend(kind);
    p.extend(body);
    p.resize(p.len().next_multiple_of(4), 0);
    let len = p.len() as u64;
    p[8..16].copy_from_slice(&len.to_le_bytes());
    let hash = md5(&p[32..]);
    p[16..32].copy_from_slice(&hash);
    p
}
fn archive() -> (Vec<u8>, Vec<u8>) {
    let file = [2; 16];
    let mut main = (SIZE as u64).to_le_bytes().to_vec();
    main.extend(1u32.to_le_bytes());
    main.extend(file);
    let mut desc = file.to_vec();
    desc.extend(md5(DATA));
    desc.extend(md5(DATA));
    desc.extend((DATA.len() as u64).to_le_bytes());
    desc.extend(b"x.mkv");
    let mut checks = file.to_vec();
    for data in slices() {
        checks.extend(md5(&data));
        checks.extend(crc32fast::hash(&data).to_le_bytes());
    }
    let mut bad = packet(MAIN, &main);
    bad[16] ^= 1;
    let mut index = [bad, b"junk".to_vec(), packet(MAIN, &main), packet(DESC, &desc)].concat();
    main[0] = 16;
    let mut corrupt = packet(MAIN, &main);
    corrupt[16] ^= 1;
    index.extend(corrupt);
    let mut volume = packet(IFSC, &checks);
    for e in [1u32, 2] {
        let mut b = e.to_le_bytes().to_vec();
        b.resize(4 + SIZE, 0);
        for (i, p) in slices().iter().enumerate() {
            gf::fold(&mut b[4..], p, gf::coeff(i, e));
        }
        volume.extend(packet(RECV, &b));
    }
    (index, volume)
}
#[derive(Default)]
struct Fixture {
    xml: String,
    articles: HashMap<String, Vec<u8>>,
}
impl Fixture {
    fn add(&mut self, name: &str, bytes: &[u8], chunk: usize) {
        self.xml += &format!("<file subject='{name}'><segments>");
        for (i, b) in bytes.chunks(chunk).enumerate() {
            let id = format!("{name}-{i}");
            self.xml += &format!("<segment number='{}' bytes='{}'>{id}</segment>", i + 1, b.len());
            self.articles.insert(id, article(b, i * chunk, bytes.len()));
        }
        self.xml += "</segments></file>";
    }
    fn client(self) -> (Nzb, Client) {
        (nzb::parse(&format!("<nzb>{}</nzb>", self.xml)).unwrap(), Client::mock(vec![server("mock", self.articles, false)]))
    }
}
fn fixture() -> Fixture {
    let (a, b) = archive();
    let mut f = Fixture::default();
    f.add("x.mkv", DATA, SIZE);
    f.add("x.par2", &a, 99);
    f.add("x.vol0+2.par2", &b, 37);
    f
}
#[test]
fn vectors() {
    assert_eq!(hex::encode(md5(b"abc")), "900150983cd24fb0d6963f7d28e17f72");
    assert_eq!(hex::encode(md5(&[b'a'; 1000000])), "7707d6ae4e027c70eea2a935c2296f21");
    assert_eq!((0..4).map(|i| gf::coeff(i, 1)).collect::<Vec<_>>(), [2, 4, 16, 128]);
    assert_eq!(gf::coeff(0, 16), 0x100b);
}
#[tokio::test]
async fn resync_and_repair() {
    let (n, c) = fixture().client();
    let mut sets = Sets::new();
    for i in [1, 2] {
        scan(&mut Stream::new(&c, &n.files[i], 0), i, &mut sets, None).await;
    }
    let s = &sets[&[1; 16]];
    assert_eq!(s.size, SIZE);
    assert!(s.complete());
    assert_eq!(s.recovery.len(), 2);
    let data = slices();
    for missing in [vec![2], vec![0, 3]] {
        let mut solver = gf::Solver::new(missing.clone());
        for r in &s.recovery {
            let bytes = payload(&c, &n, [1; 16], r).await.unwrap();
            solver.add(r.exp, bytes.clone());
            solver.add(r.exp + 65535, bytes); // dependent row
        }
        for (j, p) in data.iter().enumerate() {
            if !missing.contains(&j) {
                solver.present(j, p);
            }
        }
        assert_eq!(solver.solve().unwrap(), missing.iter().map(|&i| data[i].clone()).collect::<Vec<_>>());
    }
    let mut solver = gf::Solver::new(vec![1, 3]);
    solver.add(1, vec![0; SIZE]);
    assert!(solver.solve().unwrap_err().to_string().contains("need 2, got 1"));
}
#[tokio::test]
async fn commands() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ref");
    fs::write(&path, DATA).unwrap();
    let mut f = fixture();
    f.articles.retain(|name, _| !name.starts_with("x.mkv"));
    let (n, c) = f.client();
    let report = run(&n, &c, ".mkv", None, path.to_str()).await.unwrap();
    assert_eq!(report["verified_slices"], 4);
    assert_eq!(report["recovery_slices"], 2);
    let out = dir.path().join("slice");
    let result = run(&n, &c, ".mkv", Some((3, out.to_str().unwrap())), path.to_str()).await.unwrap();
    assert_eq!(result["equal"], true);
    assert_eq!(fs::read(out).unwrap(), &DATA[24..]);
    let mut f = fixture();
    f.articles.remove("x.mkv-1");
    let (n, c) = f.client();
    let out = dir.path().join("live");
    run(&n, &c, ".mkv", Some((1, out.to_str().unwrap())), None).await.unwrap();
    assert_eq!(fs::read(out).unwrap(), &DATA[8..16]);
}
#[tokio::test]
async fn multi_file_and_corrupt_recovery() {
    // Prepend another member to shift every target coefficient by one.
    let other = b"12345678";
    let mut main = (SIZE as u64).to_le_bytes().to_vec();
    main.extend(2u32.to_le_bytes());
    main.extend([1; 16]);
    main.extend([2; 16]);
    let mut desc = vec![1; 16];
    desc.extend(md5(other));
    desc.extend(md5(other));
    desc.extend(8u64.to_le_bytes());
    desc.extend(b"a.nfo");
    let mut checks = vec![1; 16];
    checks.extend(md5(other));
    checks.extend(crc32fast::hash(other).to_le_bytes());
    let (a, b) = archive();
    let mut index = packet(MAIN, &main);
    index.extend(packet(DESC, &desc));
    index.extend(packet(IFSC, &checks));
    let desc_start = a.windows(16).position(|w| w == DESC).unwrap() - 48;
    let len = long(&a[desc_start + 8..]) as usize;
    index.extend(&a[desc_start..desc_start + len]);
    index.extend(&b[..long(&b[8..]) as usize]);
    let mut volume = packet(RECV, &[0; 12]);
    volume[70] ^= 1;
    let mut body = 1u32.to_le_bytes().to_vec();
    body.resize(12, 0);
    gf::fold(&mut body[4..], other, 2);
    for (i, p) in slices().iter().enumerate() {
        gf::fold(&mut body[4..], p, gf::coeff(i + 1, 1));
    }
    volume.extend(packet(RECV, &body));
    let mut f = Fixture::default();
    f.add("a.nfo", other, SIZE);
    f.add("x.mkv", DATA, SIZE);
    f.articles.remove("x.mkv-0");
    f.add("x.par2", &index, 101);
    f.add("x.vol.par2", &volume, 40);
    let (n, c) = f.client();
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("slice");
    let report = run(&n, &c, ".mkv", Some((0, out.to_str().unwrap())), None).await.unwrap();
    assert_eq!(report["recovery_exponent"], 1);
    assert_eq!(fs::read(out).unwrap(), &DATA[..8]);
}
