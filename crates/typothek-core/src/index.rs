//! The facet index: one bit per filter option per family, built from the
//! snapshot and the user's data. Filtering, live counts and sorting run on
//! this in memory and never touch the database.

use std::collections::{HashMap, HashSet};

use crate::facets::{self, CLASS_NAMES, LANGUAGES, SCRIPTS};
use crate::license;
use crate::parse::Format;
use crate::snapshot::{Snapshot, FLAG_COLOR, FLAG_VARIABLE};
use crate::user::UserData;

#[derive(Debug, Clone)]
pub struct Group {
    /// Stable key, used in saved filters: `script`, `tags:12`, ...
    pub key: String,
    pub label: String,
    pub options: Vec<u32>,
    /// Set for a group of user tags.
    pub tag_group: Option<i64>,
    mask: Vec<u64>,
}

#[derive(Debug, Clone)]
pub struct OptionInfo {
    /// Stable key inside its group.
    pub key: String,
    pub label: String,
    pub group: u16,
    pub tag: Option<i64>,
    pub list: Option<i64>,
}

#[derive(Debug, Clone, Default)]
pub struct FamilyAgg {
    pub styles: u16,
    pub weight_min: u16,
    pub weight_max: u16,
    /// Weight of the face shown for the family.
    pub weight: u16,
    pub added_at: i64,
    pub recent: i64,
    /// Stars from 1 to 5; 0 = not rated.
    pub rating: u8,
    /// Lower-case text the search runs on: family, styles, foundry,
    /// designer and tags.
    pub haystack: String,
    /// At least one of its files is active.
    pub active: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Sort {
    #[default]
    Name,
    DateAdded,
    StyleCount,
    Weight,
    RecentlyUsed,
    Rating,
}

impl Sort {
    pub const ALL: [Sort; 6] =
        [Sort::Name, Sort::DateAdded, Sort::StyleCount, Sort::Weight, Sort::RecentlyUsed, Sort::Rating];

    pub fn label(self) -> &'static str {
        match self {
            Sort::Name => "Name",
            Sort::DateAdded => "Date added",
            Sort::StyleCount => "Number of styles",
            Sort::Weight => "Weight",
            Sort::RecentlyUsed => "Recently used",
            Sort::Rating => "Rating",
        }
    }
}

/// What the user has chosen in the filter panel.
#[derive(Debug, Clone, PartialEq)]
pub struct Filter {
    sel: Vec<u64>,
    pub text: String,
    pub styles_min: u16,
    /// 0 = no upper limit.
    pub styles_max: u16,
    pub weight_min: u16,
    pub weight_max: u16,
    /// Leave out families rated with one star. A view setting more than a
    /// filter: `clear` keeps it and `is_empty` does not look at it.
    pub hide_one_star: bool,
}

impl Default for Filter {
    fn default() -> Self {
        Filter {
            sel: Vec::new(),
            text: String::new(),
            styles_min: 1,
            styles_max: 0,
            weight_min: 1,
            weight_max: 1000,
            hide_one_star: false,
        }
    }
}

impl Filter {
    pub fn is_set(&self, opt: u32) -> bool {
        self.sel.get(opt as usize / 64).is_some_and(|w| w & (1 << (opt % 64)) != 0)
    }

    pub fn set(&mut self, opt: u32, on: bool) {
        let w = opt as usize / 64;
        if self.sel.len() <= w {
            self.sel.resize(w + 1, 0);
        }
        if on {
            self.sel[w] |= 1 << (opt % 64);
        } else {
            self.sel[w] &= !(1 << (opt % 64));
        }
    }

    pub fn toggle(&mut self, opt: u32) {
        let on = !self.is_set(opt);
        self.set(opt, on);
    }

    pub fn selected(&self) -> Vec<u32> {
        let mut out = Vec::new();
        for (w, word) in self.sel.iter().enumerate() {
            let mut bits = *word;
            while bits != 0 {
                out.push(w as u32 * 64 + bits.trailing_zeros());
                bits &= bits - 1;
            }
        }
        out
    }

    pub fn has_numeric(&self) -> bool {
        self.styles_min > 1 || self.styles_max != 0 || self.weight_min > 1 || self.weight_max < 1000
    }

    pub fn is_empty(&self) -> bool {
        self.sel.iter().all(|w| *w == 0) && self.text.trim().is_empty() && !self.has_numeric()
    }

    pub fn clear(&mut self) {
        *self = Filter { hide_one_star: self.hide_one_star, ..Filter::default() };
    }
}

#[derive(Debug, Default)]
pub struct Outcome {
    /// Matching families (indices into the snapshot), sorted.
    pub families: Vec<u32>,
    /// Per option: families that would match with this option chosen in its
    /// group and every other group as it is.
    pub counts: Vec<u32>,
}

#[derive(Debug, Default)]
pub struct Index {
    pub groups: Vec<Group>,
    pub options: Vec<OptionInfo>,
    pub fam: Vec<FamilyAgg>,
    words: usize,
    bits: Vec<u64>,
    by_key: HashMap<(String, String), u32>,
    by_tag: HashMap<i64, u32>,
    by_list: HashMap<i64, u32>,
}

struct Builder {
    groups: Vec<Group>,
    options: Vec<OptionInfo>,
}

impl Builder {
    fn group(&mut self, key: &str, label: &str, tag_group: Option<i64>) -> u16 {
        self.groups.push(Group {
            key: key.to_string(),
            label: label.to_string(),
            options: Vec::new(),
            tag_group,
            mask: Vec::new(),
        });
        (self.groups.len() - 1) as u16
    }

    fn option(&mut self, group: u16, key: &str, label: &str) -> u32 {
        let id = self.options.len() as u32;
        self.options.push(OptionInfo {
            key: key.to_string(),
            label: label.to_string(),
            group,
            tag: None,
            list: None,
        });
        self.groups[group as usize].options.push(id);
        id
    }
}

/// The appearance class most styles of a family were detected as. Single
/// styles can be misread (a black sans has a wide capital I).
pub fn majority_class(faces: &[crate::snapshot::FaceRecord]) -> u8 {
    let mut counts = [0u16; 16];
    for f in faces.iter().filter(|f| !f.is_duplicate()) {
        counts[(f.class & 15) as usize] += 1;
    }
    // "Unclassified" only wins if nothing else was detected.
    (1..16).max_by_key(|c| counts[*c]).filter(|c| counts[*c] > 0).unwrap_or(0) as u8
}

/// Class of the license after the user's corrections.
pub fn effective_license(
    computed: u8,
    hash: Option<&[u8; 32]>,
    path: &str,
    foundry: &str,
    overrides: &[(String, String, String)],
) -> (u8, bool) {
    let mut best: Option<(u8, usize)> = None;
    for (scope, value, class) in overrides {
        // The most specific correction wins: file, then the longest folder,
        // then the foundry.
        let rank = match scope.as_str() {
            "file" if hash.is_some_and(|h| crate::user::hex(h) == *value) => 1_000_000,
            "folder" if path.to_lowercase().starts_with(&value.to_lowercase()) => 1000 + value.len(),
            "foundry" if !foundry.is_empty() && foundry.eq_ignore_ascii_case(value) => 1,
            _ => continue,
        };
        if best.is_none_or(|(_, r)| rank > r) {
            best = Some((license::class_index(class), rank));
        }
    }
    match best {
        Some((c, _)) => (c, true),
        None => (computed, false),
    }
}

impl Index {
    pub fn build(snap: &Snapshot, user: &UserData, sources: &[(i64, String, String)]) -> Index {
        let mut b = Builder { groups: Vec::new(), options: Vec::new() };

        let g_script = b.group("script", "Writing system", None);
        let o_script: Vec<u32> = SCRIPTS.iter().map(|s| b.option(g_script, s.name, s.name)).collect();
        let g_lang = b.group("language", "Language", None);
        let o_lang: Vec<u32> = LANGUAGES.iter().map(|l| b.option(g_lang, l.name, l.name)).collect();
        let g_class = b.group("class", "Classification", None);
        let o_class: Vec<u32> = CLASS_NAMES.iter().map(|n| b.option(g_class, n, n)).collect();

        // One group per tag group; the order of the shipped ones is kept.
        let mut o_tag: HashMap<i64, u32> = HashMap::new();
        let mut tag_by_name: HashMap<(String, String), i64> = HashMap::new();
        for tg in &user.groups {
            let g = b.group(&format!("tags:{}", tg.name), &tg.name, Some(tg.id));
            for t in user.tags.iter().filter(|t| t.group_id == Some(tg.id)) {
                let o = b.option(g, &t.name, &t.name);
                b.options[o as usize].tag = Some(t.id);
                o_tag.insert(t.id, o);
                tag_by_name.insert((tg.name.clone(), t.name.clone()), t.id);
            }
        }
        let computed_tag = |group: &str, name: &str| {
            tag_by_name.get(&(group.to_string(), name.to_string())).and_then(|id| o_tag.get(id)).copied()
        };
        let t_serif = computed_tag("Serif", "All");
        let t_sans = computed_tag("Sans Serif", "All");
        let t_calli = computed_tag("Calligraphy", "All");
        let t_mono = computed_tag("Appearance", "Monospaced");

        let g_tech = b.group("technology", "Technology", None);
        let o_variable = b.option(g_tech, "variable", "Variable");
        let o_color = b.option(g_tech, "color", "Color");
        let o_static = b.option(g_tech, "none", "None");
        let g_format = b.group("format", "Format", None);
        let o_format: Vec<u32> =
            Format::ALL.iter().map(|f| b.option(g_format, f.as_str(), &f.as_str().to_uppercase())).collect();
        let g_axes = b.group("axes", "Variable axes", None);
        let o_axes: Vec<u32> = [("wght", "Weight"), ("wdth", "Width"), ("slnt", "Slant"), ("opsz", "Optical size"), ("custom", "Custom")]
            .iter()
            .map(|(k, l)| b.option(g_axes, k, l))
            .collect();
        let g_italic = b.group("italic", "Italic", None);
        let o_italic = b.option(g_italic, "yes", "Has italic");
        let g_width = b.group("width", "Width", None);
        let o_width: Vec<u32> =
            ["Condensed", "Normal", "Expanded"].iter().map(|l| b.option(g_width, l, l)).collect();
        let g_xh = b.group("x-height", "x-height", None);
        let o_xh: Vec<u32> = ["Low", "Medium", "High"].iter().map(|l| b.option(g_xh, l, l)).collect();
        let g_contrast = b.group("contrast", "Contrast", None);
        let o_contrast: Vec<u32> =
            ["Low", "Medium", "High"].iter().map(|l| b.option(g_contrast, l, l)).collect();

        let g_license = b.group("license", "License", None);
        let o_license: Vec<u32> = license::CLASSES.iter().map(|(k, l)| b.option(g_license, k, l)).collect();
        let g_use = b.group("license-use", "License allows", None);
        let o_commercial = b.option(g_use, "commercial", "Free for commercial use");
        let o_redistribute = b.option(g_use, "redistribute", "May be redistributed");
        let o_embed = b.option(g_use, "embed", "Embedding allowed");

        let g_status = b.group("status", "Status", None);
        let o_active = b.option(g_status, "active", "Active");
        let o_inactive = b.option(g_status, "inactive", "Inactive");
        let o_favorite = b.option(g_status, "favorite", "Favorite");
        let o_in_list = b.option(g_status, "in-list", "In a list");
        let o_in_project = b.option(g_status, "in-project", "In a project");
        let o_untagged = b.option(g_status, "untagged", "Untagged");
        let o_duplicate = b.option(g_status, "duplicate", "Has duplicate files");

        let g_rating = b.group("rating", "Rating", None);
        let o_rating: Vec<u32> = [
            ("5", "★★★★★"),
            ("4", "★★★★"),
            ("3", "★★★"),
            ("2", "★★"),
            ("1", "★"),
            ("none", "Not rated"),
        ]
        .iter()
        .map(|(k, l)| b.option(g_rating, k, l))
        .collect();

        let g_list = b.group("list", "Lists", None);
        let mut o_list: HashMap<i64, u32> = HashMap::new();
        for l in user.lists.iter().filter(|l| l.kind != "smart") {
            let o = b.option(g_list, &format!("{}:{}", l.kind, l.name), &l.name);
            b.options[o as usize].list = Some(l.id);
            o_list.insert(l.id, o);
        }
        let g_source = b.group("source", "Source folder", None);
        let o_source: HashMap<i64, u32> =
            sources.iter().map(|(id, path, _)| (*id, b.option(g_source, path, path))).collect();
        let system_sources: HashSet<i64> =
            sources.iter().filter(|(_, _, kind)| kind != "folder").map(|(id, _, _)| *id).collect();

        let g_foundry = b.group("foundry", "Foundry", None);
        let g_designer = b.group("designer", "Designer", None);
        let mut o_foundry: HashMap<u32, u32> = HashMap::new();
        let mut o_designer: HashMap<u32, u32> = HashMap::new();

        // Membership per family name.
        let mut lists_of: HashMap<&str, Vec<i64>> = HashMap::new();
        for (id, names) in &user.list_items {
            for n in names {
                lists_of.entry(n.as_str()).or_default().push(*id);
            }
        }
        let kind_of: HashMap<i64, &str> = user.lists.iter().map(|l| (l.id, l.kind.as_str())).collect();

        // Options for foundries and designers are created while walking the
        // families, so the bit rows are sized afterwards.
        let mut rows: Vec<Vec<u32>> = Vec::with_capacity(snap.families.len());
        let mut fam = Vec::with_capacity(snap.families.len());
        for f in &snap.families {
            let faces = &snap.faces[f.faces.clone()];
            let mut set: Vec<u32> = Vec::new();
            let mut agg = FamilyAgg { weight_min: u16::MAX, ..Default::default() };
            let mut hay = f.name.to_lowercase();
            // One class per family: the user's correction, else what most
            // of its styles were detected as.
            let class = Some(user.class_overrides.get(&*f.name).copied().unwrap_or_else(|| majority_class(faces)));
            let mut any_dup = false;
            let mut tagged = false;
            let mut seen_foundry = HashSet::new();
            for face in faces {
                if face.is_duplicate() {
                    any_dup = true;
                }
                let path = snap.path(face);
                let active = system_sources.contains(&face.source_id) || user.activations.contains_key(path);
                agg.active |= active;
                if face.is_duplicate() {
                    continue;
                }
                agg.styles += 1;
                agg.weight_min = agg.weight_min.min(face.weight);
                agg.weight_max = agg.weight_max.max(face.weight);
                agg.added_at = agg.added_at.max(face.added_at);
                hay.push('\n');
                hay.push_str(&face.style.to_lowercase());

                for (i, o) in o_script.iter().enumerate() {
                    if face.scripts & (1 << i) != 0 {
                        set.push(*o);
                    }
                }
                for (i, o) in o_lang.iter().enumerate() {
                    if face.langs & (1 << i) != 0 {
                        set.push(*o);
                    }
                }
                let c = class.unwrap_or(face.class);
                set.push(o_class[(c as usize).min(o_class.len() - 1)]);
                let auto = match c {
                    facets::CLASS_SERIF | facets::CLASS_SLAB => t_serif,
                    facets::CLASS_SANS => t_sans,
                    facets::CLASS_SCRIPT | facets::CLASS_HANDWRITING => t_calli,
                    facets::CLASS_MONO => t_mono,
                    _ => None,
                };
                set.extend(auto);

                set.push(if face.flags & FLAG_VARIABLE != 0 { o_variable } else { o_static });
                if face.flags & FLAG_COLOR != 0 {
                    set.push(o_color);
                }
                set.push(o_format[Format::ALL.iter().position(|x| *x == face.format).unwrap_or(0)]);
                for (i, o) in o_axes.iter().enumerate() {
                    if face.axes & (1 << i) != 0 {
                        set.push(*o);
                    }
                }
                if face.slant != 0 {
                    set.push(o_italic);
                }
                set.push(o_width[if face.width < 90.0 { 0 } else if face.width > 110.0 { 2 } else { 1 }]);
                if face.x_ratio > 0.0 {
                    set.push(o_xh[if face.x_ratio < 0.46 { 0 } else if face.x_ratio > 0.52 { 2 } else { 1 }]);
                }
                if face.panose[0] == 2 && face.panose[4] >= 2 {
                    set.push(o_contrast[match face.panose[4] { 2..=4 => 0, 5 | 6 => 1, _ => 2 }]);
                }

                let foundry = &snap.strings[face.foundry as usize];
                let (lic, _) =
                    effective_license(face.license, snap.hash(face), path, foundry, &user.license_overrides);
                set.push(o_license[lic as usize]);
                if license::is_open(lic) {
                    set.push(o_commercial);
                    set.push(o_redistribute);
                }
                if face.fs_type & 0x2 == 0 {
                    set.push(o_embed);
                }
                set.push(if active { o_active } else { o_inactive });
                set.extend(o_source.get(&face.source_id));

                if !foundry.is_empty() && seen_foundry.insert(face.foundry) {
                    let o = *o_foundry.entry(face.foundry).or_insert_with(|| b.option(g_foundry, foundry, foundry));
                    set.push(o);
                    hay.push('\n');
                    hay.push_str(&foundry.to_lowercase());
                }
                let designer = &snap.strings[face.designer as usize];
                if !designer.is_empty() && seen_foundry.insert(face.designer | 0x8000_0000) {
                    let o = *o_designer.entry(face.designer).or_insert_with(|| b.option(g_designer, designer, designer));
                    set.push(o);
                    hay.push('\n');
                    hay.push_str(&designer.to_lowercase());
                }
                // Tags given to this style only.
                if let Some(h) = snap.hash(face) {
                    if let Some(ov) = user.face_tags.get(&(h.to_vec(), face.face_index)) {
                        for (tag, present) in ov {
                            if *present {
                                set.extend(o_tag.get(tag));
                                tagged = true;
                            }
                        }
                    }
                }
            }
            if any_dup {
                set.push(o_duplicate);
            }
            if let Some(tags) = user.family_tags.get(&*f.name) {
                for t in tags {
                    if let Some(o) = o_tag.get(t) {
                        set.push(*o);
                        tagged = true;
                        hay.push('\n');
                        hay.push_str(&b.options[*o as usize].label.to_lowercase());
                    }
                }
            }
            if !tagged {
                set.push(o_untagged);
            }
            for id in lists_of.get(&*f.name).map(Vec::as_slice).unwrap_or(&[]) {
                set.extend(o_list.get(id));
                match kind_of.get(id).copied() {
                    Some("favorites") => set.push(o_favorite),
                    Some("project") => set.push(o_in_project),
                    Some("list") => set.push(o_in_list),
                    _ => {}
                }
            }
            if agg.weight_min == u16::MAX {
                agg.weight_min = 0;
            }
            agg.weight = faces
                .iter()
                .min_by_key(|x| (x.is_duplicate(), x.slant != 0, (x.weight as i32 - 400).abs()))
                .map(|x| x.weight)
                .unwrap_or(400);
            agg.recent = user.recent.get(&*f.name).copied().unwrap_or(0);
            agg.rating = user.ratings.get(&*f.name).copied().unwrap_or(0).min(5);
            set.push(o_rating[if agg.rating == 0 { 5 } else { 5 - agg.rating as usize }]);
            agg.haystack = hay;
            fam.push(agg);
            rows.push(set);
        }

        // Foundries and designers read better in alphabetical order.
        for g in [g_foundry, g_designer] {
            let mut opts = std::mem::take(&mut b.groups[g as usize].options);
            opts.sort_by_key(|o| b.options[*o as usize].label.to_lowercase());
            b.groups[g as usize].options = opts;
        }

        let words = b.options.len().div_ceil(64).max(1);
        let mut bits = vec![0u64; words * rows.len()];
        for (i, set) in rows.iter().enumerate() {
            for o in set {
                bits[i * words + *o as usize / 64] |= 1 << (o % 64);
            }
        }
        for g in &mut b.groups {
            g.mask = vec![0u64; words];
            for o in &g.options {
                g.mask[*o as usize / 64] |= 1 << (o % 64);
            }
        }
        let by_key = b
            .options
            .iter()
            .enumerate()
            .map(|(i, o)| ((b.groups[o.group as usize].key.clone(), o.key.clone()), i as u32))
            .collect();
        Index { groups: b.groups, options: b.options, fam, words, bits, by_key, by_tag: o_tag, by_list: o_list }
    }

    pub fn option(&self, group: &str, key: &str) -> Option<u32> {
        self.by_key.get(&(group.to_string(), key.to_string())).copied()
    }

    pub fn tag_option(&self, tag: i64) -> Option<u32> {
        self.by_tag.get(&tag).copied()
    }

    pub fn list_option(&self, list: i64) -> Option<u32> {
        self.by_list.get(&list).copied()
    }

    pub fn group(&self, key: &str) -> Option<&Group> {
        self.groups.iter().find(|g| g.key == key)
    }

    pub fn has(&self, family: u32, opt: u32) -> bool {
        self.bits[family as usize * self.words + opt as usize / 64] & (1 << (opt % 64)) != 0
    }

    /// Runs the filter and counts every option.
    pub fn apply(&self, filter: &Filter, sort: Sort, snap: &Snapshot) -> Outcome {
        let w = self.words;
        // Per group with a choice: the chosen bits of that group.
        let mut active: Vec<(usize, Vec<u64>)> = Vec::new();
        for (gi, g) in self.groups.iter().enumerate() {
            let sel: Vec<u64> =
                (0..w).map(|i| g.mask[i] & filter.sel.get(i).copied().unwrap_or(0)).collect();
            if sel.iter().any(|x| *x != 0) {
                active.push((gi, sel));
            }
        }
        let text = filter.text.trim().to_lowercase();
        let terms: Vec<&str> = text.split_whitespace().collect();
        let numeric = filter.has_numeric();
        let mut out = Outcome { families: Vec::new(), counts: vec![0; self.options.len()] };

        for (i, agg) in self.fam.iter().enumerate() {
            if agg.styles == 0 {
                continue;
            }
            if numeric
                && (agg.styles < filter.styles_min
                    || (filter.styles_max != 0 && agg.styles > filter.styles_max)
                    || agg.weight_max < filter.weight_min
                    || agg.weight_min > filter.weight_max)
            {
                continue;
            }
            if !terms.iter().all(|t| agg.haystack.contains(t)) {
                continue;
            }
            if filter.hide_one_star && agg.rating == 1 {
                continue;
            }
            let row = &self.bits[i * w..(i + 1) * w];
            let mut failed: Option<usize> = None;
            let mut fails = 0;
            for (gi, sel) in &active {
                if !row.iter().zip(sel).any(|(a, b)| a & b != 0) {
                    fails += 1;
                    failed = Some(*gi);
                    if fails > 1 {
                        break;
                    }
                }
            }
            if fails > 1 {
                continue;
            }
            // A family that fails exactly one group still counts for the
            // options of that group: choosing one of them would bring it in.
            let mask = failed.map(|g| &self.groups[g].mask);
            for (wi, word) in row.iter().enumerate() {
                let mut bits = match mask {
                    Some(m) => word & m[wi],
                    None => *word,
                };
                while bits != 0 {
                    out.counts[wi * 64 + bits.trailing_zeros() as usize] += 1;
                    bits &= bits - 1;
                }
            }
            if fails == 0 {
                out.families.push(i as u32);
            }
        }

        match sort {
            Sort::Name => {}
            Sort::DateAdded => out.families.sort_by_key(|f| std::cmp::Reverse(self.fam[*f as usize].added_at)),
            Sort::StyleCount => out.families.sort_by_key(|f| std::cmp::Reverse(self.fam[*f as usize].styles)),
            Sort::Weight => out.families.sort_by_key(|f| self.fam[*f as usize].weight),
            Sort::RecentlyUsed => out.families.sort_by_key(|f| std::cmp::Reverse(self.fam[*f as usize].recent)),
            Sort::Rating => out.families.sort_by_key(|f| std::cmp::Reverse(self.fam[*f as usize].rating)),
        }
        let _ = snap;
        out
    }

    /// A filter as text, for a smart list: one `group=key|key` per line.
    pub fn filter_to_text(&self, f: &Filter) -> String {
        let mut lines = Vec::new();
        for g in &self.groups {
            let keys: Vec<&str> = g
                .options
                .iter()
                .filter(|o| f.is_set(**o))
                .map(|o| self.options[*o as usize].key.as_str())
                .collect();
            if !keys.is_empty() {
                lines.push(format!("{}={}", g.key, keys.join("|")));
            }
        }
        if !f.text.trim().is_empty() {
            lines.push(format!("text={}", f.text.trim()));
        }
        if f.has_numeric() {
            lines.push(format!("numbers={},{},{},{}", f.styles_min, f.styles_max, f.weight_min, f.weight_max));
        }
        lines.join("\n")
    }

    /// Reads a saved filter. Options that no longer exist are dropped.
    pub fn filter_from_text(&self, text: &str) -> Filter {
        let mut f = Filter::default();
        for line in text.lines() {
            let Some((group, value)) = line.split_once('=') else { continue };
            match group {
                "text" => f.text = value.to_string(),
                "numbers" => {
                    let n: Vec<u16> = value.split(',').filter_map(|x| x.parse().ok()).collect();
                    if n.len() == 4 {
                        (f.styles_min, f.styles_max, f.weight_min, f.weight_max) = (n[0], n[1], n[2], n[3]);
                    }
                }
                _ => {
                    for key in value.split('|') {
                        if let Some(o) = self.option(group, key) {
                            f.set(o, true);
                        }
                    }
                }
            }
        }
        f
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;
    use crate::snapshot::{FaceRecord, FamilyRecord};

    fn face(family: u32, weight: u16, scripts: u64, class: u8) -> FaceRecord {
        FaceRecord {
            face_id: 0, file_id: 0, source_id: 1, family, path: 0, face_index: 0,
            style: "Regular".into(), weight, width: 100.0, slant: 0, format: Format::Ttf, flags: 0,
            color_flags: 0, fs_type: 0, family_class: 0, panose: [0; 10], codepoint_count: 0,
            scripts, langs: scripts & 1, class, x_ratio: 0.5, axes: 0, added_at: family as i64,
            designer: 0, foundry: 0, license: 0,
        }
    }

    fn library(n: usize) -> Snapshot {
        let mut s = Snapshot::default();
        s.paths.push("x.ttf".into());
        s.hashes.push(None);
        s.strings.push("".into());
        for i in 0..n {
            let scripts = if i % 2 == 0 { 1 } else { 1 | (1 << 3) };
            let class = if i % 3 == 0 { facets::CLASS_SERIF } else { facets::CLASS_SANS };
            s.families.push(FamilyRecord { id: i as i64, name: format!("Family {i:05}").into(), faces: i..i + 1 });
            s.faces.push(face(i as u32, 400, scripts, class));
        }
        s
    }

    #[test]
    fn filters_counts_and_saved_filters() {
        let db = Db::open_in_memory().unwrap();
        let user = UserData::load(&db).unwrap();
        let snap = library(600);
        let ix = Index::build(&snap, &user, &[(1, "C:\\Fonts".into(), "folder".into())]);
        let all = ix.apply(&Filter::default(), Sort::Name, &snap);
        assert_eq!(all.families.len(), 600);

        let cyr = ix.option("script", "Cyrillic").unwrap();
        let serif = ix.option("class", "Serif").unwrap();
        let sans = ix.option("class", "Sans serif").unwrap();
        assert_eq!(all.counts[cyr as usize], 300);
        assert_eq!(all.counts[serif as usize], 200);

        let mut f = Filter::default();
        f.set(cyr, true);
        f.set(serif, true);
        let out = ix.apply(&f, Sort::Name, &snap);
        assert_eq!(out.families.len(), 100, "AND across groups");
        // Counts inside a group ignore that group's own choice.
        assert_eq!(out.counts[sans as usize], 200);
        f.set(sans, true);
        assert_eq!(ix.apply(&f, Sort::Name, &snap).families.len(), 300, "OR inside a group");

        // The computed "All" tag of Serif follows the class.
        let serif_all = ix.option("tags:Serif", "All").unwrap();
        assert_eq!(all.counts[serif_all as usize], 200);

        f.text = "family 0001".into();
        let text = ix.filter_to_text(&f);
        assert_eq!(ix.filter_from_text(&text), f);
        assert_eq!(ix.apply(&f, Sort::DateAdded, &snap).families, vec![19, 17, 15, 13, 11, 1]);
    }

    #[test]
    fn stretch_library_filters_inside_the_budget() {
        let db = Db::open_in_memory().unwrap();
        let user = UserData::load(&db).unwrap();
        let snap = library(50_000);
        let ix = Index::build(&snap, &user, &[(1, "C:\\Fonts".into(), "folder".into())]);
        let mut f = Filter::default();
        f.set(ix.option("script", "Cyrillic").unwrap(), true);
        let t = std::time::Instant::now();
        let out = ix.apply(&f, Sort::Name, &snap);
        let facet = t.elapsed();
        f.text = "family 49".into();
        let t = std::time::Instant::now();
        ix.apply(&f, Sort::Name, &snap);
        let search = t.elapsed();
        assert_eq!(out.families.len(), 25_000);
        println!("50,000 families: facet change {facet:?}, text search {search:?}");
        if !cfg!(debug_assertions) {
            assert!(facet.as_millis() <= 16, "facet change took {facet:?}");
            assert!(search.as_millis() <= 30, "text search took {search:?}");
        }
    }
}
