use pyo3::prelude::*;
use std::collections::HashMap;
use std::path::Path;
use std::sync::OnceLock;

struct PoolBuilder {
    strings: Vec<Box<str>>,
    index: HashMap<Box<str>, u32>,
}

impl PoolBuilder {
    fn new() -> Self {
        let mut pb = Self {
            strings: Vec::with_capacity(8_192),
            index: HashMap::with_capacity(8_192),
        };
        pb.intern("");
        pb
    }

    fn intern(&mut self, s: &str) -> u32 {
        if let Some(&id) = self.index.get(s) {
            return id;
        }
        let id = self.strings.len() as u32;
        let boxed: Box<str> = s.into();
        self.index.insert(boxed.clone(), id);
        self.strings.push(boxed);
        id
    }

    fn freeze(self) -> Box<[Box<str>]> {
        self.strings.into_boxed_slice()
    }
}

#[inline]
fn calc_oeb(fr: i32, to: i32) -> u8 {
    let r_fr = if fr % 2 == 0 { b'E' } else { b'O' };
    let r_to = if to % 2 == 0 { b'E' } else { b'O' };
    if r_fr != r_to { b'B' } else { r_fr }
}

#[inline]
fn oeb_eq(oeb_byte: u8, parity: &str) -> bool {
    parity.as_bytes() == [oeb_byte]
}

fn join_base(pre: &str, name: &str, suffix: &str, post: &str) -> String {
    let mut parts = Vec::with_capacity(4);
    for p in [pre, name, suffix, post] {
        for tok in p.split_whitespace() {
            parts.push(tok);
        }
    }
    parts.join(" ")
}

// ============================================================================
// Compact Centerline Store (~2 MB vs ~35 MB in Python)
// ============================================================================

#[derive(Clone, Copy)]
struct CenterlineRow {
    pre: u32,
    suffix: u32,
    post: u32,
    from_left: i32,
    to_left: i32,
    from_right: i32,
    to_right: i32,
    street_code: u32,
    cl_seg_id: u32,
    cl_responsibility: u32,
    oeb_left: u8,
    oeb_right: u8,
}

struct CenterlineStore {
    pool: Box<[Box<str>]>,
    rows: Box<[CenterlineRow]>,
    by_base: HashMap<Box<str>, (u32, u32)>,
    by_name: HashMap<Box<str>, (u32, u32)>,
    name_fw: Vec<Vec<String>>,
}

impl CenterlineStore {
    #[inline]
    fn s(&self, id: u32) -> &str {
        &self.pool[id as usize]
    }

    fn slice_for<'a>(
        &'a self,
        map: &HashMap<Box<str>, (u32, u32)>,
        key: &str,
    ) -> &'a [CenterlineRow] {
        match map.get(key) {
            Some(&(lo, hi)) if hi > lo => &self.rows[lo as usize..hi as usize],
            _ => &[],
        }
    }
}

#[derive(Clone, Copy)]
struct AliasRow {
    from_left: i32,
    to_left: i32,
    from_right: i32,
    to_right: i32,
    oeb_left: u8,
    oeb_right: u8,
    cl_pre: u32,
    cl_name: u32,
    cl_suffix: u32,
    cl_post: u32,
    cl_name_full: u32,
}

struct AliasStore {
    pool: Box<[Box<str>]>,
    rows: Box<[AliasRow]>,
    by_base: HashMap<Box<str>, (u32, u32)>,
}

impl AliasStore {
    #[inline]
    fn s(&self, id: u32) -> &str {
        &self.pool[id as usize]
    }

    fn slice_for<'a>(&'a self, key: &str) -> &'a [AliasRow] {
        match self.by_base.get(key) {
            Some(&(lo, hi)) if hi > lo => &self.rows[lo as usize..hi as usize],
            _ => &[],
        }
    }
}

static CL_STORE: OnceLock<CenterlineStore> = OnceLock::new();
static AL_STORE: OnceLock<AliasStore> = OnceLock::new();

fn load_cl_store(csv_path: &Path) -> Result<CenterlineStore, String> {
    let mut rdr = csv::ReaderBuilder::new()
        .has_headers(false)
        .from_path(csv_path)
        .map_err(|e| format!("Error opening {}: {}", csv_path.display(), e))?;

    let mut pool = PoolBuilder::new();
    let mut rows = Vec::with_capacity(45_000);
    let mut by_base: HashMap<Box<str>, (u32, u32)> = HashMap::with_capacity(8_192);
    let mut by_name: HashMap<Box<str>, (u32, u32)> = HashMap::with_capacity(4_096);

    let mut i: i64 = 0;
    let mut j: i64 = 0;
    let mut jbase: i64 = 0;
    let mut p_name = String::new();
    let mut p_base = String::new();

    let mut record = csv::StringRecord::new();
    while rdr
        .read_record(&mut record)
        .map_err(|e| format!("CSV read error: {}", e))?
    {
        if i == 0 {
            i += 1;
            continue;
        }
        if record.len() < 11 {
            continue;
        }
        let pre = record[0].trim();
        let name = record[1].trim();
        let suffix = record[2].trim();
        let post = record[3].trim();
        let base = join_base(pre, name, suffix, post);

        if name != p_name.as_str() {
            if j > 0 {
                by_name.insert(p_name.as_str().into(), ((j - 1) as u32, (i - 1) as u32));
            }
            j = i;
        }
        if base.as_str() != p_base.as_str() {
            if jbase > 0 {
                by_base.insert(p_base.as_str().into(), ((jbase - 1) as u32, (i - 1) as u32));
            }
            jbase = i;
        }

        let from_left = record[4].parse::<i32>().unwrap_or(0);
        let to_left = record[5].parse::<i32>().unwrap_or(0);
        let from_right = record[6].parse::<i32>().unwrap_or(0);
        let to_right = record[7].parse::<i32>().unwrap_or(0);

        rows.push(CenterlineRow {
            pre: pool.intern(pre),
            suffix: pool.intern(suffix),
            post: pool.intern(post),
            from_left,
            to_left,
            from_right,
            to_right,
            street_code: pool.intern(&record[8]),
            cl_seg_id: pool.intern(&record[9]),
            cl_responsibility: pool.intern(record[10].trim()),
            oeb_left: calc_oeb(from_left, to_left),
            oeb_right: calc_oeb(from_right, to_right),
        });

        p_name.clear();
        p_name.push_str(name);
        p_base = base;
        i += 1;
    }

    if jbase > 0 {
        by_base.insert(p_base.as_str().into(), ((jbase - 1) as u32, (i - 1) as u32));
    }

    // Build 26-bucket fuzzy street name list matching create_cl_name_fw()
    let mut name_fw: Vec<Vec<String>> = (0..26).map(|_| Vec::new()).collect();
    for key in by_name.keys() {
        if key.len() <= 4 {
            continue;
        }
        let b = key.as_bytes()[0];
        if (65..=90).contains(&b) {
            name_fw[(b - 65) as usize].push(key.to_string());
        }
    }
    for bucket in &mut name_fw {
        bucket.sort();
    }

    by_base.shrink_to_fit();
    by_name.shrink_to_fit();

    Ok(CenterlineStore {
        pool: pool.freeze(),
        rows: rows.into_boxed_slice(),
        by_base,
        by_name,
        name_fw,
    })
}

fn load_al_store(csv_path: &Path) -> Result<AliasStore, String> {
    let mut rdr = csv::ReaderBuilder::new()
        .has_headers(false)
        .from_path(csv_path)
        .map_err(|e| format!("Error opening {}: {}", csv_path.display(), e))?;

    let mut pool = PoolBuilder::new();
    let mut rows = Vec::with_capacity(4_000);
    let mut by_base: HashMap<Box<str>, (u32, u32)> = HashMap::with_capacity(1_024);

    let mut i: i64 = 0;
    let mut jbase: i64 = 0;
    let mut p_base = String::new();

    let mut record = csv::StringRecord::new();
    while rdr
        .read_record(&mut record)
        .map_err(|e| format!("CSV read error: {}", e))?
    {
        if i == 0 {
            i += 1;
            continue;
        }
        if record.len() < 16 {
            continue;
        }
        let pre = record[0].trim();
        let name = record[1].trim();
        let suffix = record[2].trim();
        let post = record[3].trim();
        let base = join_base(pre, name, suffix, post);

        if base.as_str() != p_base.as_str() {
            if jbase > 0 {
                by_base.insert(p_base.as_str().into(), ((jbase - 1) as u32, (i - 1) as u32));
            }
            jbase = i;
        }

        let from_left = record[4].parse::<i32>().unwrap_or(0);
        let to_left = record[5].parse::<i32>().unwrap_or(0);
        let from_right = record[6].parse::<i32>().unwrap_or(0);
        let to_right = record[7].parse::<i32>().unwrap_or(0);

        rows.push(AliasRow {
            from_left,
            to_left,
            from_right,
            to_right,
            oeb_left: calc_oeb(from_left, to_left),
            oeb_right: calc_oeb(from_right, to_right),
            cl_pre: pool.intern(record[11].trim()),
            cl_name: pool.intern(record[12].trim()),
            cl_suffix: pool.intern(record[13].trim()),
            cl_post: pool.intern(record[14].trim()),
            cl_name_full: pool.intern(record[15].trim()),
        });

        p_base = base;
        i += 1;
    }

    if jbase > 0 {
        by_base.insert(p_base.as_str().into(), ((jbase - 1) as u32, (i - 1) as u32));
    }
    by_base.shrink_to_fit();

    Ok(AliasStore {
        pool: pool.freeze(),
        rows: rows.into_boxed_slice(),
        by_base,
    })
}

#[pyclass]
#[derive(Default)]
struct ClUpdate {
    #[pyo3(get)]
    street_full: Option<String>,
    #[pyo3(get)]
    street_predir: Option<String>,
    #[pyo3(get)]
    street_name: Option<String>,
    #[pyo3(get)]
    street_suffix: Option<String>,
    #[pyo3(get)]
    street_postdir: Option<String>,
    #[pyo3(get)]
    street_code: Option<String>,
    #[pyo3(get)]
    is_centerline_match: bool,
    #[pyo3(get)]
    cl_seg_id: Option<String>,
    #[pyo3(get)]
    cl_responsibility: Option<String>,
    #[pyo3(get)]
    cl_addr_match: Option<String>,
    #[pyo3(get)]
    addr_full: Option<String>,
    #[pyo3(get)]
    addr_uber_type: Option<String>,
    #[pyo3(get)]
    clear_unit: bool,
    #[pyo3(get)]
    need_fuzzy: bool,
}

fn find_alias_match<'a>(
    al_store: Option<&'a AliasStore>,
    street_full: &str,
    low_num: i32,
    parity: &str,
) -> Option<&'a AliasRow> {
    let al_store = al_store?;
    for al in al_store.slice_for(street_full) {
        if (al.from_left <= low_num && low_num <= al.to_left && oeb_eq(al.oeb_left, parity))
            || (al.from_right <= low_num && low_num <= al.to_right && oeb_eq(al.oeb_right, parity))
        {
            return Some(al);
        }
    }
    None
}

#[inline]
fn compat_eq(a: &str, b: &str) -> bool {
    a.is_empty() || b.is_empty() || a == b
}

#[inline]
fn compat_neq(a: &str, b: &str) -> bool {
    a.is_empty() || b.is_empty() || a != b
}

fn run_cl_lookup(
    cl_store: &CenterlineStore,
    al_store: Option<&AliasStore>,
    init_street_full: &str,
    init_street_name: &str,
    init_predir: &str,
    init_suffix: &str,
    init_postdir: &str,
    low_num: i32,
    parity: &str,
    unit_type: &str,
    unit_num: &str,
    addr_uber_type: &str,
    max_range: i32,
) -> ClUpdate {
    let mut out = ClUpdate::default();
    let mut cur_full = init_street_full.to_owned();
    let mut cur_name = init_street_name.to_owned();
    let mut cur_pre = init_predir.to_owned();
    let mut cur_suf = init_suffix.to_owned();
    let mut cur_post = init_postdir.to_owned();

    for _depth in 0..4 {
        let centerlines = cl_store.slice_for(&cl_store.by_base, &cur_full);
        if !centerlines.is_empty() {
            let mut matches: Vec<&CenterlineRow> = Vec::new();
            let mut cur_closest: Option<&CenterlineRow> = None;
            let mut cur_closest_offset: i32 = i32::MAX;
            let mut cur_closest_addr: i32 = 0;

            for cl in centerlines {
                if cl.from_left <= low_num && low_num <= cl.to_left && oeb_eq(cl.oeb_left, parity) {
                    matches.push(cl);
                } else if cl.from_right <= low_num
                    && low_num <= cl.to_right
                    && oeb_eq(cl.oeb_right, parity)
                {
                    matches.push(cl);
                } else if cl.from_left != 0 {
                    let d1 = (cl.from_left - low_num).abs();
                    if cur_closest.is_none() || d1 < cur_closest_offset {
                        cur_closest_offset = d1;
                        cur_closest = Some(cl);
                        cur_closest_addr = cl.from_left;
                    }
                    let d2 = (cl.from_right - low_num).abs();
                    if d2 < cur_closest_offset {
                        cur_closest_offset = d2;
                        cur_closest = Some(cl);
                        cur_closest_addr = cl.from_right;
                    }
                    let d3 = (low_num - cl.to_left).abs();
                    if d3 < cur_closest_offset {
                        cur_closest_offset = d3;
                        cur_closest = Some(cl);
                        cur_closest_addr = cl.to_left;
                    }
                    let d4 = (low_num - cl.to_right).abs();
                    if d4 < cur_closest_offset {
                        cur_closest_offset = d4;
                        cur_closest = Some(cl);
                        cur_closest_addr = cl.to_right;
                    }
                }
            }

            if matches.is_empty() {
                if let Some(al) = find_alias_match(al_store, &cur_full, low_num, parity) {
                    let als = al_store.unwrap();
                    cur_full = als.s(al.cl_name_full).to_owned();
                    cur_pre = als.s(al.cl_pre).to_owned();
                    cur_name = als.s(al.cl_name).to_owned();
                    cur_suf = als.s(al.cl_suffix).to_owned();
                    cur_post = als.s(al.cl_post).to_owned();
                    out.street_full = Some(cur_full.clone());
                    out.street_predir = Some(cur_pre.clone());
                    out.street_name = Some(cur_name.clone());
                    out.street_suffix = Some(cur_suf.clone());
                    out.street_postdir = Some(cur_post.clone());
                    continue;
                }

                if low_num == -1 {
                    if let Some(cl) = cur_closest {
                        out.street_code = Some(cl_store.s(cl.street_code).to_owned());
                        out.is_centerline_match = true;
                        return out;
                    }
                }

                if let Some(cl) = cur_closest {
                    if cur_closest_offset < max_range {
                        out.street_code = Some(cl_store.s(cl.street_code).to_owned());
                        out.cl_seg_id = Some(cl_store.s(cl.cl_seg_id).to_owned());
                        out.cl_responsibility = Some(cl_store.s(cl.cl_responsibility).to_owned());
                        out.cl_addr_match = Some(format!("RANGE:{}", cur_closest_offset));
                        out.addr_full = Some(cur_closest_addr.to_string());
                        return out;
                    }
                }

                if addr_uber_type != "intersection_addr" {
                    out.addr_uber_type = Some("street".to_owned());
                }
                let last_cl = centerlines.last().unwrap();
                out.street_code = Some(cl_store.s(last_cl.street_code).to_owned());
                out.cl_addr_match = Some("MATCH TO STREET. ADDR NUMBER NO MATCH".to_owned());
                return out;
            }

            if matches.len() == 1 {
                let m = matches[0];
                out.street_code = Some(cl_store.s(m.street_code).to_owned());
                out.cl_seg_id = Some(cl_store.s(m.cl_seg_id).to_owned());
                out.cl_responsibility = Some(cl_store.s(m.cl_responsibility).to_owned());
                out.cl_addr_match = Some("A".to_owned());
                return out;
            }

            let last_cl = centerlines.last().unwrap();
            out.street_code = Some(cl_store.s(last_cl.street_code).to_owned());
            out.cl_addr_match = Some("AM".to_owned());
            return out;
        }

        // No base match -> check alias
        if let Some(al) = find_alias_match(al_store, &cur_full, low_num, parity) {
            let als = al_store.unwrap();
            cur_full = als.s(al.cl_name_full).to_owned();
            cur_pre = als.s(al.cl_pre).to_owned();
            cur_name = als.s(al.cl_name).to_owned();
            cur_suf = als.s(al.cl_suffix).to_owned();
            cur_post = als.s(al.cl_post).to_owned();
            out.street_full = Some(cur_full.clone());
            out.street_predir = Some(cur_pre.clone());
            out.street_name = Some(cur_name.clone());
            out.street_suffix = Some(cur_suf.clone());
            out.street_postdir = Some(cur_post.clone());
            continue;
        }

        // Fallback: street name only
        let by_name = cl_store.slice_for(&cl_store.by_name, &cur_name);
        if !by_name.is_empty() {
            let mut matches: Vec<&CenterlineRow> = Vec::new();
            for row in by_name {
                let side_ok = (row.from_left <= low_num
                    && low_num <= row.to_left
                    && oeb_eq(row.oeb_left, parity))
                    || (row.from_right <= low_num
                        && low_num <= row.to_right
                        && oeb_eq(row.oeb_right, parity));
                if side_ok
                    && compat_eq(&cur_pre, cl_store.s(row.pre))
                    && compat_eq(&cur_post, cl_store.s(row.post))
                    && compat_eq(&cur_suf, cl_store.s(row.suffix))
                {
                    matches.push(row);
                }
            }

            if matches.is_empty() {
                for row in by_name {
                    let side_ok = (row.from_left <= low_num
                        && low_num <= row.to_left
                        && oeb_eq(row.oeb_left, parity))
                        || (row.from_right <= low_num
                            && low_num <= row.to_right
                            && oeb_eq(row.oeb_right, parity));
                    if side_ok
                        && compat_eq(&cur_pre, cl_store.s(row.pre))
                        && compat_eq(&cur_post, cl_store.s(row.post))
                        && compat_neq(&cur_suf, cl_store.s(row.suffix))
                    {
                        matches.push(row);
                    }
                }
                if matches.is_empty() {
                    out.cl_addr_match = Some("NONE".to_owned());
                    return out;
                }
                if matches.len() > 1 {
                    out.cl_addr_match = Some("MULTI2".to_owned());
                    return out;
                }
                let m = matches[0];
                let mut mtype = String::from("SS");
                let m_pre = cl_store.s(m.pre);
                let m_post = cl_store.s(m.post);
                let m_suf = cl_store.s(m.suffix);
                if cur_pre != m_pre {
                    mtype.push_str(" Pre");
                    out.street_predir = Some(m_pre.to_owned());
                }
                if cur_post != m_post {
                    mtype.push_str(" Post");
                    out.street_postdir = Some(m_post.to_owned());
                }
                if cur_suf != m_suf {
                    mtype.push_str(" Suffix");
                    out.street_suffix = Some(m_suf.to_owned());
                }
                out.street_code = Some(cl_store.s(m.street_code).to_owned());
                out.cl_seg_id = Some(cl_store.s(m.cl_seg_id).to_owned());
                out.cl_responsibility = Some(cl_store.s(m.cl_responsibility).to_owned());
                out.cl_addr_match = Some(mtype);
                return out;
            }

            if matches.len() == 1 {
                let m = matches[0];
                let mut mtype = String::from("B");
                let m_pre = cl_store.s(m.pre);
                let m_post = cl_store.s(m.post);
                let m_suf = cl_store.s(m.suffix);
                if cur_pre != m_pre {
                    mtype.push_str(" Pre");
                    out.street_predir = Some(m_pre.to_owned());
                }
                if cur_post != m_post {
                    mtype.push_str(" Post");
                    out.street_postdir = Some(m_post.to_owned());
                    if m_post == unit_num && unit_type == "#" {
                        out.clear_unit = true;
                    }
                }
                if cur_suf != m_suf {
                    mtype.push_str(" Suffix");
                    out.street_suffix = Some(m_suf.to_owned());
                }
                out.street_code = Some(cl_store.s(m.street_code).to_owned());
                out.cl_seg_id = Some(cl_store.s(m.cl_seg_id).to_owned());
                out.cl_responsibility = Some(cl_store.s(m.cl_responsibility).to_owned());
                out.cl_addr_match = Some(mtype);
                return out;
            }

            let last_row = by_name.last().unwrap();
            out.street_code = Some(cl_store.s(last_row.street_code).to_owned());
            out.cl_addr_match = Some("MULTI".to_owned());
            return out;
        }

        if cur_name.len() > 3 && cur_name.chars().all(|c| c.is_alphabetic()) {
            out.need_fuzzy = true;
        }
        return out;
    }

    out
}

#[pyfunction]
fn load_cl(csv_path: &str) -> PyResult<bool> {
    if CL_STORE.get().is_some() {
        return Ok(true);
    }
    let path = Path::new(csv_path);
    if !path.is_file() {
        return Ok(false);
    }
    let store = load_cl_store(path).map_err(pyo3::exceptions::PyIOError::new_err)?;
    let _ = CL_STORE.set(store);
    Ok(true)
}

#[pyfunction]
fn load_al(csv_path: &str) -> PyResult<bool> {
    if AL_STORE.get().is_some() {
        return Ok(true);
    }
    let path = Path::new(csv_path);
    if !path.is_file() {
        return Ok(false);
    }
    let store = load_al_store(path).map_err(pyo3::exceptions::PyIOError::new_err)?;
    let _ = AL_STORE.set(store);
    Ok(true)
}

#[pyfunction]
fn get_cl_name_fw() -> Vec<Vec<String>> {
    CL_STORE
        .get()
        .map(|s| s.name_fw.clone())
        .unwrap_or_else(|| (0..26).map(|_| Vec::new()).collect())
}

#[pyfunction]
#[pyo3(signature = (street_full, street_name, predir, suffix, postdir, low_num, parity, unit_type, unit_num, addr_uber_type, max_range))]
fn lookup_cl_info(
    street_full: &str,
    street_name: &str,
    predir: &str,
    suffix: &str,
    postdir: &str,
    low_num: i32,
    parity: &str,
    unit_type: &str,
    unit_num: &str,
    addr_uber_type: &str,
    max_range: i32,
) -> ClUpdate {
    let Some(cl_store) = CL_STORE.get() else {
        return ClUpdate::default();
    };
    run_cl_lookup(
        cl_store,
        AL_STORE.get(),
        street_full,
        street_name,
        predir,
        suffix,
        postdir,
        low_num,
        parity,
        unit_type,
        unit_num,
        addr_uber_type,
        max_range,
    )
}

#[pyfunction]
fn lookup_cl_street2(street_2_full: &str) -> Option<String> {
    let cl_store = CL_STORE.get()?;
    let rows = cl_store.slice_for(&cl_store.by_base, street_2_full);
    rows.first().map(|r| cl_store.s(r.street_code).to_owned())
}

#[pyfunction]
fn cl_stats() -> (usize, usize) {
    let cl = CL_STORE.get().map(|s| s.rows.len()).unwrap_or(0);
    let al = AL_STORE.get().map(|s| s.rows.len()).unwrap_or(0);
    (cl, al)
}

#[pymodule]
fn _rust(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(load_cl, m)?)?;
    m.add_function(wrap_pyfunction!(load_al, m)?)?;
    m.add_function(wrap_pyfunction!(get_cl_name_fw, m)?)?;
    m.add_function(wrap_pyfunction!(lookup_cl_info, m)?)?;
    m.add_function(wrap_pyfunction!(lookup_cl_street2, m)?)?;
    m.add_function(wrap_pyfunction!(cl_stats, m)?)?;
    Ok(())
}
