pub mod app;
pub mod gesture;
pub mod history;
pub mod layout;
pub mod library;
pub mod online;
pub mod prefs;
pub mod puzzle;
pub mod render;
pub mod render_library;
pub mod render_stats;
pub mod stats;
pub mod stroke;

/// Crash-safe atomic file write (write `.tmp`, optionally `sync_data`, rename over target)
/// so sudden power loss or USB mount on Kobo FAT32 never produces 0-byte corrupted saves.
/// Mid-solving saves pass `durable = false` to avoid 20–80 ms eMMC `fdatasync` stalls on every stroke;
/// sleep, exit, settings, and library metadata pass `durable = true`.
pub(crate) fn write_atomic(
    path: &std::path::Path,
    bytes: &[u8],
    durable: bool,
) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut tmp = path.as_os_str().to_os_string();
    tmp.push(".tmp");
    let tmp_path = std::path::PathBuf::from(tmp);
    {
        let mut f = std::fs::File::create(&tmp_path)?;
        f.write_all(bytes)?;
        if durable {
            let _ = f.sync_data();
        }
    }
    if let Err(err) = std::fs::rename(&tmp_path, path) {
        // Fallback if a platform/FS refuses overwriting rename: remove target then rename.
        let _ = std::fs::remove_file(path);
        if std::fs::rename(&tmp_path, path).is_err() {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(err);
        }
    }
    Ok(())
}

pub(crate) fn backup_path(path: &std::path::Path) -> std::path::PathBuf {
    let mut bak = path.as_os_str().to_os_string();
    bak.push(".bak");
    std::path::PathBuf::from(bak)
}

/// Atomic write plus an atomic `.bak` mirror on durable saves so a FAT32 cluster
/// glitch on Kobo never silently wipes settings, library metadata, stats, or sheets.
pub(crate) fn write_atomic_with_backup(
    path: &std::path::Path,
    bytes: &[u8],
    durable: bool,
) -> std::io::Result<()> {
    write_atomic(path, bytes, durable)?;
    if durable {
        let bak = backup_path(path);
        let _ = write_atomic(&bak, bytes, true);
    }
    Ok(())
}

/// Loads JSON from `path`, falling back automatically to `<path>.bak` if `path`
/// is missing or corrupted. Returns `(parsed, raw_text)`.
pub(crate) fn load_json_with_backup<T: serde::de::DeserializeOwned>(
    path: &std::path::Path,
) -> Option<(T, String)> {
    for candidate in [path.to_path_buf(), backup_path(path)] {
        if let Ok(raw) = std::fs::read_to_string(&candidate) {
            if let Ok(val) = serde_json::from_str::<T>(&raw) {
                return Some((val, raw));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use crate::gesture::{ActiveGesture, ActiveTool};
    use crate::history::PuzzleDoc;
    use crate::layout::PuzzleLayout;
    use crate::prefs::{DesignStyle, PenHardware, Preferences, StylusAction};
    use crate::puzzle::{solve_line_logic, starter_folio, CellState, Puzzle};
    use crate::stroke::StrokePoint;

    #[test]
    fn all_starter_folio_puzzles_are_uniquely_line_solvable() {
        let folio = starter_folio();
        assert_eq!(folio.len(), 8);
        let mut failures = Vec::new();
        for p in &folio {
            let solved = solve_line_logic(p.width, p.height, &p.row_clues, &p.col_clues);
            if solved.as_ref() != Some(&p.solution) {
                failures.push(format!("#{} '{}'", p.number, p.title));
            }
        }
        assert!(
            failures.is_empty(),
            "Puzzles not purely line-solvable: {:?}",
            failures
        );
    }

    #[test]
    fn non_parser_parses_standard_format() {
        let sample = r#"
title "Plus"
by "Test"
width 5
height 5

rows
1
1
5
1
1

columns
1
1
5
1
1
"#;
        let p = Puzzle::parse_non("plus", 99, sample).expect("valid .non");
        assert_eq!(p.title, "Plus");
        assert_eq!(p.width, 5);
        assert_eq!(p.height, 5);
        assert!(p.solution[12]);
        assert!(!p.solution[0]);
    }

    #[test]
    fn scrub_to_fill_and_undo_snap_roundtrip() {
        let p = &starter_folio()[0];
        let layout = PuzzleLayout::compute(p, DesignStyle::Instrument);
        let mut doc = PuzzleDoc::new(&p.id, p.width, p.height);
        let mut prefs = Preferences {
            auto_fill_line_back: false,
            auto_fill_shaded: true,
            ..Default::default()
        };
        prefs.set_fill_percent(25);
        prefs.set_nib_boldness_mm(0.40);

        let r = layout.cell_rect(1, 1);
        let s = layout.cell_size as f32;
        let mut pts = Vec::new();
        for row in 0..12 {
            let v = 0.10 + (row as f32 / 11.0) * 0.80;
            let u = if row % 2 == 0 { 0.10 } else { 0.90 };
            pts.push((r.x0 as f32 + u * s, r.y0 as f32 + v * s));
        }

        let (mut gest, _) = ActiveGesture::begin(
            ActiveTool::SmartPencil,
            StrokePoint::new(pts[0].0, pts[0].1, 0.5),
            &mut doc,
            &layout,
            &prefs,
        );
        for &(x, y) in &pts[1..] {
            gest.extend(StrokePoint::new(x, y, 0.5), &mut doc, &layout, &prefs);
        }
        gest.finish(&mut doc, &layout, &prefs);

        assert_eq!(doc.cell(1, 1), CellState::Filled);
        assert_eq!(doc.strokes.len(), 0);

        // Undo #1 (Undo-Snap): restores exact raw graphite stroke
        assert!(doc.undo());
        assert_eq!(doc.cell(1, 1), CellState::Empty);
        assert_eq!(doc.strokes.len(), 1);

        // Undo #2: deletes stroke
        assert!(doc.undo());
        assert_eq!(doc.strokes.len(), 0);

        // Redo walks cleanly back to solid black
        assert!(doc.redo());
        assert_eq!(doc.strokes.len(), 1);
        assert!(doc.redo());
        assert_eq!(doc.cell(1, 1), CellState::Filled);
    }

    #[test]
    fn straight_line_through_centers_creates_x_strip_but_gridline_stays_graphite() {
        let p = &starter_folio()[1];
        let layout = PuzzleLayout::compute(p, DesignStyle::Instrument);
        let mut doc = PuzzleDoc::new(&p.id, p.width, p.height);
        let prefs = Preferences::default();

        let (x_start, y_mid) = layout.cell_center(2, 1);
        let (x_end, _) = layout.cell_center(2, 5);
        let (mut g, _) = ActiveGesture::begin(
            ActiveTool::SmartPencil,
            StrokePoint::new(x_start - 8.0, y_mid, 0.5),
            &mut doc,
            &layout,
            &prefs,
        );
        for i in 1..=16 {
            let t = i as f32 / 16.0;
            let x = (x_start - 8.0) + (x_end + 8.0 - (x_start - 8.0)) * t;
            g.extend(StrokePoint::new(x, y_mid, 0.5), &mut doc, &layout, &prefs);
        }
        g.finish(&mut doc, &layout, &prefs);

        for c in 1..=5 {
            assert_eq!(doc.cell(2, c), CellState::Crossed);
        }
        assert_eq!(doc.strokes.len(), 0);

        // Straight line drawn right along grid border -> stays raw graphite!
        let border_y = (layout.grid_rect.y0 + 5 * layout.cell_size) as f32;
        let (mut g2, _) = ActiveGesture::begin(
            ActiveTool::SmartPencil,
            StrokePoint::new(x_start, border_y, 0.5),
            &mut doc,
            &layout,
            &prefs,
        );
        for i in 1..=12 {
            let t = i as f32 / 12.0;
            let x = x_start + (x_end - x_start) * t;
            g2.extend(StrokePoint::new(x, border_y, 0.5), &mut doc, &layout, &prefs);
        }
        g2.finish(&mut doc, &layout, &prefs);

        assert_eq!(doc.strokes.len(), 1);
        assert_eq!(doc.cell(4, 2), CellState::Empty);
        assert_eq!(doc.cell(5, 2), CellState::Empty);
    }

    #[test]
    fn single_cell_two_slashes_snap_to_cross() {
        let p = &starter_folio()[1];
        let layout = PuzzleLayout::compute(p, DesignStyle::Paperback);
        let mut doc = PuzzleDoc::new(&p.id, p.width, p.height);
        let prefs = Preferences::default();

        let r = layout.cell_rect(3, 4);
        let s = layout.cell_size as f32;

        let (mut g1, _) = ActiveGesture::begin(
            ActiveTool::SmartPencil,
            StrokePoint::new(r.x0 as f32 + 0.22 * s, r.y0 as f32 + 0.22 * s, 0.5),
            &mut doc,
            &layout,
            &prefs,
        );
        g1.extend(
            StrokePoint::new(r.x0 as f32 + 0.78 * s, r.y0 as f32 + 0.78 * s, 0.5),
            &mut doc,
            &layout,
            &prefs,
        );
        g1.finish(&mut doc, &layout, &prefs);
        assert_eq!(doc.cell(3, 4), CellState::Empty);
        assert_eq!(doc.strokes.len(), 1);

        let (mut g2, _) = ActiveGesture::begin(
            ActiveTool::SmartPencil,
            StrokePoint::new(r.x0 as f32 + 0.78 * s, r.y0 as f32 + 0.22 * s, 0.5),
            &mut doc,
            &layout,
            &prefs,
        );
        g2.extend(
            StrokePoint::new(r.x0 as f32 + 0.22 * s, r.y0 as f32 + 0.78 * s, 0.5),
            &mut doc,
            &layout,
            &prefs,
        );
        g2.finish(&mut doc, &layout, &prefs);

        assert_eq!(doc.cell(3, 4), CellState::Crossed);
        assert_eq!(doc.strokes.len(), 0);
        assert!(doc.undo());
        assert_eq!(doc.cell(3, 4), CellState::Empty);
        assert_eq!(doc.strokes.len(), 2);
    }

    #[test]
    fn chisel_marker_fill_black_sweeps_row_and_undoes_atomically() {
        let p = &starter_folio()[1];
        let layout = PuzzleLayout::compute(p, DesignStyle::Pocket);
        let mut doc = PuzzleDoc::new(&p.id, p.width, p.height);
        let prefs = Preferences::default();

        let (x0, y) = layout.cell_center(0, 0);
        let (x1, _) = layout.cell_center(0, 6);
        let (mut g, _) = ActiveGesture::begin(
            ActiveTool::FillBlack,
            StrokePoint::new(x0, y, 0.5),
            &mut doc,
            &layout,
            &prefs,
        );
        // Fast single jump across 7 cells — interpolation guarantees none are skipped!
        g.extend(StrokePoint::new(x1, y, 0.5), &mut doc, &layout, &prefs);
        g.finish(&mut doc, &layout, &prefs);

        for c in 0..=6 {
            assert_eq!(doc.cell(0, c), CellState::Filled);
        }
        assert!(doc.undo());
        for c in 0..=6 {
            assert_eq!(doc.cell(0, c), CellState::Empty);
        }
    }

    #[test]
    fn metapen_hardware_normalization_and_reset_defaults() {
        let mut prefs = Preferences::default();
        // Default: Thumb = Erase, Tail = FillBlack
        assert_eq!(prefs.resolve_stylus_action(true, false), Some(StylusAction::Erase));
        assert_eq!(prefs.resolve_stylus_action(false, true), Some(StylusAction::FillBlack));

        // Metapen M2 reverses raw evdev barrel/tail codes -> normalized by resolve_stylus_action
        prefs.pen_hardware = PenHardware::MetapenM2;
        assert_eq!(prefs.resolve_stylus_action(false, true), Some(StylusAction::Erase));
        assert_eq!(prefs.resolve_stylus_action(true, false), Some(StylusAction::FillBlack));

        prefs.reset_to_defaults();
        assert_eq!(prefs.pen_hardware, PenHardware::KoboStylus2);
        assert_eq!(prefs.design_style, DesignStyle::Instrument);
    }

    #[test]
    fn webpbn_catalog_parser_direct_id_and_xml_work() {
        use crate::online::{parse_direct_webpbn_id, parse_find_catalog, parse_webpbn_xml};

        // Direct ID & URL parsing
        assert_eq!(parse_direct_webpbn_id("21011"), Some(21011));
        assert_eq!(parse_direct_webpbn_id("#21011"), Some(21011));
        assert_eq!(
            parse_direct_webpbn_id("https://webpbn.com/play.cgi?id=21011&sid="),
            Some(21011)
        );
        assert_eq!(parse_direct_webpbn_id("https://webpbn.com/30111"), Some(30111));
        assert_eq!(parse_direct_webpbn_id("cat"), None);
        assert_eq!(parse_direct_webpbn_id("@jan"), None);

        // Live table row HTML parsing
        let row_html = r#"<tr><td><img src="img/w.gif"></td><td><a href="play.cgi?id=21011&amp;sid=">#21011:
Not another cat</a></td>
<td><img src="img/star17.gif"></td><td><img src="img/star7.gif"></td>
<td></td><td align="center"><a href="read.cgi?type=P&amp;id=21011&amp;sid=">30</a></td>
<td>20x20</td><td align="center">2</td>
<td>Kristen Vognild (<a href="/show_profile.cgi?key=kristen">kristen</a>)</td></tr>"#;
        let rows = parse_find_catalog(row_html);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].canonical_id, "webpbn-21011");
        assert_eq!(rows[0].display_id, "#21011");
        assert_eq!(rows[0].fetch_target, "21011");
        assert_eq!(rows[0].title, "Not another cat");
        assert_eq!(rows[0].author, "Kristen Vognild");
        assert_eq!((rows[0].width, rows[0].height), (20, 20));
        assert_eq!(rows[0].quality, Some(4.25));
        assert_eq!(rows[0].difficulty, Some(1.75));
        assert_eq!(rows[0].extra_meta, "30 cmts");

        let xml = r#"<?xml version="1.0"?>
<puzzleset>
<puzzle type="grid" defaultcolor="black">
<title>Dancer &amp; Friends</title>
<author>Jan Wolter</author>
<color name="white" char=".">FFFFFF</color>
<color name="black" char="X">000000</color>
<clues type="columns">
<line><count>2</count><count>1</count></line>
<line><count>2</count><count>1</count><count>3</count></line>
<line><count>7</count></line>
<line><count>1</count><count>3</count></line>
<line><count>2</count><count>1</count></line>
</clues>
<clues type="rows">
<line><count>2</count></line>
<line><count>2</count><count>1</count></line>
<line><count>1</count><count>1</count></line>
<line><count>3</count></line>
<line><count>1</count><count>1</count></line>
<line><count>1</count><count>1</count></line>
<line><count>2</count></line>
<line><count>1</count><count>1</count></line>
<line><count>1</count><count>2</count></line>
<line><count>2</count></line>
</clues>
</puzzle>
</puzzleset>"#;
        let p = parse_webpbn_xml(xml, 1, 9, true).expect("valid webpbn xml");
        assert_eq!(p.title, "Dancer & Friends");
        assert_eq!(p.author, "Jan Wolter");
        assert_eq!(p.width, 5);
        assert_eq!(p.height, 10);
        assert_eq!(p.solution.len(), 50);
    }

    #[test]
    fn permanent_solved_registry_folders_and_local_filtering_work() {
        use crate::library::{
            filter_and_sort_library, FolderFilter, LibraryMeta, LocalQuery, LocalSortOrder,
            LocalStatusFilter,
        };
        use crate::online::SizeFilter;

        let tmp = std::env::temp_dir().join("sumi_test_library_meta");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let puzzles = starter_folio();
        let mut docs: Vec<PuzzleDoc> = puzzles
            .iter()
            .map(|p| PuzzleDoc::new(&p.id, p.width, p.height))
            .collect();
        let mut meta = LibraryMeta::default();

        // Mark #1 solved and verify permanent record survives removal
        for (i, &b) in puzzles[0].solution.iter().enumerate() {
            docs[0].cells[i] = if b { CellState::Filled } else { CellState::Empty };
        }
        docs[0].solved = true;
        meta.mark_solved(&puzzles[0].id);
        assert!(meta.is_solved(&puzzles[0].id));

        // Create folder, assign puzzle #5, rename folder, delete folder safely
        assert_eq!(meta.create_folder("Shrines", &tmp), Some("Shrines".into()));
        meta.assign_folder(&puzzles[4].id, Some("Shrines"));
        assert_eq!(meta.folder_of(&puzzles[4]), Some("Shrines"));

        assert_eq!(
            meta.rename_folder("Shrines", "Japan", &tmp),
            Some("Japan".into())
        );
        assert_eq!(meta.folder_of(&puzzles[4]), Some("Japan"));

        // Filter by folder
        let mut q = LocalQuery {
            folder: FolderFilter::Named("Japan".into()),
            ..Default::default()
        };
        assert_eq!(filter_and_sort_library(&puzzles, &docs, &meta, &q), vec![4]);

        // Filter by Size Large (20x20) + Sort by Largest
        q = LocalQuery::default();
        q.size = SizeFilter::Large;
        q.sort = LocalSortOrder::Largest;
        assert_eq!(filter_and_sort_library(&puzzles, &docs, &meta, &q), vec![7]);

        // Pin puzzle #8 and filter Pinned
        meta.toggle_pin(&puzzles[7].id);
        q = LocalQuery::default();
        q.status = LocalStatusFilter::Pinned;
        assert_eq!(filter_and_sort_library(&puzzles, &docs, &meta, &q), vec![7]);

        // Safe delete folder -> puzzle moves cleanly back to Unsorted!
        meta.delete_folder("Japan", &tmp);
        assert_eq!(meta.folder_of(&puzzles[4]), None);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn hanjiestar_nonogramdb_and_universal_direct_import_work() {
        use crate::online::{
            parse_direct_import, parse_hanjiestar_catalog, parse_hanjiestar_player_id,
            parse_hanjiestar_puzzle_html, parse_nonogramdb_tree_json, DirectImport, OnlineSource,
        };

        // 1. Universal direct import detection
        assert_eq!(
            parse_direct_import("21011", OnlineSource::WebPbn),
            Some(DirectImport::WebPbn(21011))
        );
        // Bare numbers search catalog on Nonogram-DB (e.g., 42.non!), while #21011 works everywhere
        assert_eq!(parse_direct_import("42", OnlineSource::NonogramDb), None);
        assert_eq!(
            parse_direct_import("#21011", OnlineSource::NonogramDb),
            Some(DirectImport::WebPbn(21011))
        );
        assert_eq!(
            parse_direct_import(
                "https://www.hanjie-star.com/en-us/picross-puzzles/taureau/5f101ddff4082d0001aae5c3",
                OnlineSource::WebPbn
            ),
            Some(DirectImport::HanjieStar {
                id_hex: "5f101ddff4082d0001aae5c3".into(),
                url: "https://www.hanjie-star.com/en-us/picross-puzzles/taureau/5f101ddff4082d0001aae5c3".into(),
            })
        );
        assert_eq!(
            parse_direct_import(
                "https://raw.githubusercontent.com/Sprunth/nonogram-db/master/db/gnonograms/42.non",
                OnlineSource::HanjieStar
            ),
            Some(DirectImport::NonUrl(
                "https://raw.githubusercontent.com/Sprunth/nonogram-db/master/db/gnonograms/42.non".into()
            ))
        );

        // 2. Hanjie-Star catalog HTML + player lookup + puzzle HTML clues
        let hs_catalog = r#"
<ul class="pagination pagination-sm" data-pagination-count-pages="3414" data-pagination-current-page="1"></ul>
<a class="item item-full" href="https://www.hanjie-star.com/en-us/picross-puzzles/taureau/5f101ddff4082d0001aae5c3" data-toggle="tooltip" data-html="true" title="<b>Solved</b> 501<br /><b>Median time</b> 10:53<br /><b>Resolution Rate</b> 33.0%">
    <h6 class="title">taureau</h6>
    <div class="subdesc"><b>Author</b> coste.charlotte12</div>
    <div class="subdesc"><b>Size</b> 15x15</div>
    <span class="badge badge-info"><i class="fas fa-heart"></i>432</span>
</a>"#;
        let (cards, pages) = parse_hanjiestar_catalog(hs_catalog);
        assert_eq!(pages, Some(3414));
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0].canonical_id, "hanjiestar-5f101ddff4082d0001aae5c3");
        assert_eq!(cards[0].title, "taureau");
        assert_eq!(cards[0].author, "coste.charlotte12");
        assert_eq!((cards[0].width, cards[0].height), (15, 15));
        assert!(cards[0].extra_meta.contains("432 hearts"));
        assert!(cards[0].extra_meta.contains("33% pass"));

        let player_html = r#"<div class="row" data-id="5f101dcff4082d0001aa48c5"><h6 class="content">serban</h6></div>"#;
        assert_eq!(
            parse_hanjiestar_player_id(player_html, "serban"),
            Some("5f101dcff4082d0001aa48c5".into())
        );

        let hs_puzzle = r#"
<title>Picross puzzle &#34;Plus&#34; created by &#34;serban&#34;, September 23, 2026</title>
<h1>Plus</h1>
<div id="puzzle-play" data-rows-count="5" data-rows-hints="1;1;5;1;1" data-cols-count="5" data-cols-hints="1;1;5;1;1">"#;
        let pz = parse_hanjiestar_puzzle_html(hs_puzzle, "5f101ddff4082d0001aae5c3", 10, true)
            .expect("valid hanjie-star puzzle");
        assert_eq!(pz.id, "hanjiestar-5f101ddff4082d0001aae5c3");
        assert_eq!(pz.title, "Plus");
        assert_eq!(pz.author, "serban");
        assert_eq!((pz.width, pz.height), (5, 5));
        assert!(pz.solution[12]);

        // 3. Nonogram-DB GitHub tree JSON parser
        let tree_json = r#"{"tree":[
            {"path":"db/gnonograms/42.non","type":"blob"},
            {"path":"db/qnonograms/collection1/harbor_ship.non","type":"blob"},
            {"path":"README.md","type":"blob"}
        ]}"#;
        let ndb = parse_nonogramdb_tree_json(tree_json).expect("valid tree json");
        assert_eq!(ndb.len(), 2);
        assert_eq!(ndb[0].canonical_id, "nonogramdb-gnonograms-42");
        assert_eq!(ndb[0].display_id, "GNon");
        assert_eq!(ndb[1].title, "Harbor Ship");
        assert_eq!(ndb[1].display_id, "QNon");
    }

    #[test]
    #[ignore]
    fn live_end_to_end_all_three_sources() {
        use crate::online::{
            spawn_catalog_search, spawn_fetch_entry, BrowseQuery, HanjieTag, OnlineEvent,
            OnlineSource, SizeFilter,
        };

        let tmp = std::env::temp_dir().join("sumi_live_multi_source_test");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        // 1. Live WebPBN search + download
        let q1 = BrowseQuery::default();
        let rx1 = spawn_catalog_search(q1);
        let mut entries1 = Vec::new();
        while let Ok(ev) = rx1.recv() {
            match ev {
                OnlineEvent::CatalogLoaded { entries, .. } => {
                    entries1 = entries;
                    break;
                }
                OnlineEvent::Error(e) => panic!("WebPBN search failed: {}", e),
                _ => {}
            }
        }
        assert!(!entries1.is_empty(), "WebPBN returned empty catalog");
        println!("WebPBN live page 1: {} entries, first='{}'", entries1.len(), entries1[0].title);

        let rx1_dl = spawn_fetch_entry(entries1[0].clone(), tmp.clone(), 1, false, true, false);
        let mut got1 = None;
        while let Ok(ev) = rx1_dl.recv() {
            match ev {
                OnlineEvent::PuzzleDownloaded { puzzle, .. } => {
                    got1 = Some(puzzle);
                    break;
                }
                OnlineEvent::Error(e) => panic!("WebPBN download failed: {}", e),
                _ => {}
            }
        }
        let p1 = got1.expect("WebPBN puzzle downloaded");
        println!("WebPBN downloaded: {} ({}x{}) by {}", p1.title, p1.width, p1.height, p1.author);

        // 2. Live Hanjie-Star search (with Tag=Animal + Size=10-15 + @author lookup test) + download
        let q2 = BrowseQuery {
            source: OnlineSource::HanjieStar,
            hanjie_tag: HanjieTag::Animal,
            size: SizeFilter::Medium,
            ..Default::default()
        };
        let rx2 = spawn_catalog_search(q2);
        let mut entries2 = Vec::new();
        while let Ok(ev) = rx2.recv() {
            match ev {
                OnlineEvent::CatalogLoaded { entries, total_pages, .. } => {
                    println!("Hanjie-Star filtered Animal 10-15: {} entries on UI page 1 (total_pages={:?})", entries.len(), total_pages);
                    entries2 = entries;
                    break;
                }
                OnlineEvent::Error(e) => panic!("Hanjie-Star search failed: {}", e),
                _ => {}
            }
        }
        assert_eq!(entries2.len(), 12, "Hanjie-Star UI page 1 should slice 12 cards");
        // Download first entry (allow lookahead fallback false so any real puzzle verifies end-to-end)
        let rx2_dl = spawn_fetch_entry(entries2[0].clone(), tmp.clone(), 2, false, false, false);
        let mut got2 = None;
        while let Ok(ev) = rx2_dl.recv() {
            match ev {
                OnlineEvent::PuzzleDownloaded { puzzle, .. } => {
                    got2 = Some(puzzle);
                    break;
                }
                OnlineEvent::Error(e) => panic!("Hanjie-Star download failed: {}", e),
                _ => {}
            }
        }
        let p2 = got2.expect("Hanjie-Star puzzle downloaded");
        println!(
            "Hanjie-Star downloaded: '{}' ({}x{}) by {}, has_key={}",
            p2.title,
            p2.width,
            p2.height,
            p2.author,
            p2.has_answer_key()
        );

        // Hanjie-Star @author lookup test
        let q2_auth = BrowseQuery {
            source: OnlineSource::HanjieStar,
            search_text: "@serban".into(),
            ..Default::default()
        };
        let rx2a = spawn_catalog_search(q2_auth);
        let mut auth_entries = Vec::new();
        while let Ok(ev) = rx2a.recv() {
            match ev {
                OnlineEvent::CatalogLoaded { entries, .. } => {
                    auth_entries = entries;
                    break;
                }
                OnlineEvent::Error(e) => panic!("Hanjie-Star @author failed: {}", e),
                _ => {}
            }
        }
        assert!(!auth_entries.is_empty(), "@serban should match Hanjie-Star puzzles");
        println!("Hanjie-Star @serban: {} entries, first='{}'", auth_entries.len(), auth_entries[0].title);

        // 3. Live Nonogram-DB GitHub tree search + .non download
        let q3 = BrowseQuery {
            source: OnlineSource::NonogramDb,
            ..Default::default()
        };
        let rx3 = spawn_catalog_search(q3);
        let mut entries3 = Vec::new();
        while let Ok(ev) = rx3.recv() {
            match ev {
                OnlineEvent::CatalogLoaded { entries, total_pages, .. } => {
                    println!("Nonogram-DB page 1: {} entries (total_pages={:?})", entries.len(), total_pages);
                    entries3 = entries;
                    break;
                }
                OnlineEvent::Error(e) => panic!("Nonogram-DB search failed: {}", e),
                _ => {}
            }
        }
        assert!(!entries3.is_empty(), "Nonogram-DB returned empty catalog");
        let rx3_dl = spawn_fetch_entry(entries3[0].clone(), tmp.clone(), 3, false, false, false);
        let mut got3 = None;
        while let Ok(ev) = rx3_dl.recv() {
            match ev {
                OnlineEvent::PuzzleDownloaded { puzzle, .. } => {
                    got3 = Some(puzzle);
                    break;
                }
                OnlineEvent::Error(e) => panic!("Nonogram-DB download failed: {}", e),
                _ => {}
            }
        }
        let p3 = got3.expect("Nonogram-DB puzzle downloaded");
        println!(
            "Nonogram-DB downloaded: '{}' ({}x{}) by {}, has_key={}",
            p3.title,
            p3.width,
            p3.height,
            p3.author,
            p3.has_answer_key()
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn button_double_tap_resets_zoom_and_refresh_cadence_fires_full_clean() {
        use crate::app::{PhysicalButton, SumiApp, BUTTON_DOUBLE_TAP_MS, CARD_LONG_PRESS_MS};
        use crate::prefs::RefreshCadence;
        use crate::render::{RefreshKind, Renderer};

        let tmp = std::env::temp_dir().join("sumi_test_double_tap");
        let _ = std::fs::remove_dir_all(&tmp);
        let mut app = SumiApp::new(tmp.clone());
        let mut renderer = Renderer::new();
        let _ = app.render_if_needed(&mut renderer);

        // Quick tap on Starter Folio folder AFTER 5 seconds of idle MUST open the folder (NOT trigger hold!)
        app.tick(100);
        app.on_pen_down(200.0, 260.0, 0.7, false, false, &mut renderer);
        app.tick(5_100); // simulates waking from 5s poll(-1) right before lifting!
        app.on_pen_up();
        assert!(!app.manage_mode, "quick tap after idle MUST NOT falsely trigger long-press Manage Mode!");
        assert_eq!(
            app.local_query.folder,
            crate::library::FolderFilter::Named(crate::library::STARTER_FOLDER_NAME.into()),
            "tapping Starter Folio folder card should open that folder!"
        );
        let _ = app.render_if_needed(&mut renderer);

        // Long-press on first Puzzle card inside Starter Folio enters multi-select Manage Mode with 1 card selected!
        app.sync_clock_ms(6_000);
        app.on_pen_down(200.0, 260.0, 0.7, false, false, &mut renderer);
        app.tick(6_000);
        app.tick(6_000 + CARD_LONG_PRESS_MS + 10);
        app.on_pen_up();
        assert!(app.manage_mode, "long-press on card should enter Manage Mode");
        assert_eq!(app.selected_ids.len(), 1, "held card should be selected");
        app.manage_mode = false;
        app.selected_ids.clear();

        app.open_puzzle(0);
        let _ = app.render_if_needed(&mut renderer);

        // Zoom in first
        app.on_zoom(2.0, 600.0, 800.0);
        assert!(app.viewport.is_zoomed());
        let _ = app.render_if_needed(&mut renderer);

        // Double-tap BOTTOM button (same button as Full Peek!) -> resets zoom immediately!
        app.on_button_down(PhysicalButton::Bottom, 100);
        app.on_button_up(PhysicalButton::Bottom, 140);
        assert!(app.viewport.is_zoomed(), "waiting for potential second tap");
        app.on_button_down(PhysicalButton::Bottom, 220);
        app.on_button_up(PhysicalButton::Bottom, 260);
        assert!(!app.viewport.is_zoomed(), "bottom double-tap should reset zoom!");
        let req = app.render_if_needed(&mut renderer).expect("refresh requested");
        assert_eq!(req.kind, RefreshKind::FullClean);

        // Double-tap TOP button -> triggers instant FullClean refresh!
        app.on_button_down(PhysicalButton::Top, 1000);
        app.on_button_up(PhysicalButton::Top, 1030);
        app.on_button_down(PhysicalButton::Top, 1120);
        app.on_button_up(PhysicalButton::Top, 1150);
        let req = app.render_if_needed(&mut renderer).expect("full refresh requested");
        assert_eq!(req.kind, RefreshKind::FullClean);

        // Default RefreshCadence is Manual ("Scene Changes") -> pen-ups use CleanPartial, Every4 flashes on 4th
        assert_eq!(app.prefs.refresh_cadence, RefreshCadence::Manual);
        app.prefs.refresh_cadence = RefreshCadence::Every4;
        let lay = app.current_layout().unwrap();
        let (cx, cy) = lay.cell_center(0, 0);
        for step in 1..=4 {
            app.on_pen_down(cx, cy, 0.7, false, false, &mut renderer);
            app.on_pen_up();
            let req = app.render_if_needed(&mut renderer).expect("pen-up must ALWAYS trigger refresh");
            if step < 4 {
                assert_eq!(req.kind, RefreshKind::CleanPartial, "step {}", step);
            } else {
                assert_eq!(req.kind, RefreshKind::FullClean, "4th step must trigger FullClean");
            }
        }

        // Single-tap deferred undo fires cleanly once BUTTON_DOUBLE_TAP_MS expires
        let before_strokes = app.docs[0].strokes.len();
        assert!(before_strokes >= 1);
        app.on_button_down(PhysicalButton::Top, 2000);
        app.on_button_up(PhysicalButton::Top, 2040);
        app.tick(2040 + BUTTON_DOUBLE_TAP_MS + 10);
        assert_eq!(app.docs[0].strokes.len(), before_strokes - 1, "deferred single-tap Undo should fire");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn area_percent_75_is_genuinely_strict_and_honors_boldness() {
        let p = &starter_folio()[1]; // 10x10
        let layout = PuzzleLayout::compute(p, DesignStyle::Instrument);
        let mut doc = PuzzleDoc::new(&p.id, p.width, p.height);
        let mut prefs = Preferences {
            auto_fill_line_back: false,
            auto_fill_shaded: true,
            ..Default::default()
        };
        prefs.set_fill_percent(75);
        prefs.set_nib_boldness_mm(0.25);

        let r = layout.cell_rect(2, 2);
        let s = layout.cell_size as f32;

        // 1. A quick 3-pass scribble (~20% of the square) MUST NOT snap at 75%!
        let light_pts = [
            (r.x0 as f32 + 0.15 * s, r.y0 as f32 + 0.25 * s),
            (r.x0 as f32 + 0.85 * s, r.y0 as f32 + 0.25 * s),
            (r.x0 as f32 + 0.15 * s, r.y0 as f32 + 0.45 * s),
            (r.x0 as f32 + 0.85 * s, r.y0 as f32 + 0.45 * s),
        ];
        let (mut g1, _) = ActiveGesture::begin(
            ActiveTool::SmartPencil,
            StrokePoint::new(light_pts[0].0, light_pts[0].1, 0.6),
            &mut doc,
            &layout,
            &prefs,
        );
        for &(x, y) in &light_pts[1..] {
            g1.extend(StrokePoint::new(x, y, 0.6), &mut doc, &layout, &prefs);
        }
        g1.finish(&mut doc, &layout, &prefs);
        assert_eq!(
            doc.cell(2, 2),
            CellState::Empty,
            "3-pass scribble must NOT prematurely snap at 75% fill threshold!"
        );

        // 2. Thoroughly coloring >75% of the square (26 evenly spaced passes across the interior) MUST snap!
        let (mut g2, _) = ActiveGesture::begin(
            ActiveTool::SmartPencil,
            StrokePoint::new(r.x0 as f32 + 0.03 * s, r.y0 as f32 + 0.03 * s, 0.6),
            &mut doc,
            &layout,
            &prefs,
        );
        for row in 0..26 {
            let v = 0.03 + (row as f32 / 25.0) * 0.94;
            let (u0, u1) = if row % 2 == 0 { (0.03, 0.97) } else { (0.97, 0.03) };
            g2.extend(
                StrokePoint::new(r.x0 as f32 + u0 * s, r.y0 as f32 + v * s, 0.6),
                &mut doc,
                &layout,
                &prefs,
            );
            g2.extend(
                StrokePoint::new(r.x0 as f32 + u1 * s, r.y0 as f32 + v * s, 0.6),
                &mut doc,
                &layout,
                &prefs,
            );
        }
        g2.finish(&mut doc, &layout, &prefs);
        assert_eq!(
            doc.cell(2, 2),
            CellState::Filled,
            "coloring >75% of the square must snap cleanly to Filled!"
        );
        assert_eq!(
            doc.strokes.len(),
            0,
            "prior shading strokes inside the newly filled cell must be cleaned up on snap!"
        );
        assert!(doc.undo());
        assert_eq!(doc.cell(2, 2), CellState::Empty);
        assert_eq!(doc.strokes.len(), 2, "Undo-Snap must restore both shading strokes losslessly!");

        // 3. Full 5%–100% range: 5% clamps cleanly, and 100% rejects 80% shading but snaps full coloring!
        prefs.set_fill_percent(1);
        assert_eq!(prefs.fill_percent, 5);
        prefs.set_fill_percent(100);
        assert_eq!(prefs.fill_percent, 100);
        let r33 = layout.cell_rect(3, 3);
        let (mut g80, _) = ActiveGesture::begin(
            ActiveTool::SmartPencil,
            StrokePoint::new(r33.x0 as f32 + 0.03 * s, r33.y0 as f32 + 0.03 * s, 0.6),
            &mut doc,
            &layout,
            &prefs,
        );
        for row in 0..26 {
            let v = 0.03 + (row as f32 / 25.0) * 0.94;
            let (u0, u1) = if row % 2 == 0 { (0.03, 0.97) } else { (0.97, 0.03) };
            g80.extend(StrokePoint::new(r33.x0 as f32 + u0 * s, r33.y0 as f32 + v * s, 0.6), &mut doc, &layout, &prefs);
            g80.extend(StrokePoint::new(r33.x0 as f32 + u1 * s, r33.y0 as f32 + v * s, 0.6), &mut doc, &layout, &prefs);
        }
        g80.finish(&mut doc, &layout, &prefs);
        assert_eq!(
            doc.cell(3, 3),
            CellState::Empty,
            "partial ~80% shading must NOT snap when fill_percent is 100%!"
        );
        let r34 = layout.cell_rect(3, 4);
        let (mut g100, _) = ActiveGesture::begin(
            ActiveTool::SmartPencil,
            StrokePoint::new(r34.x0 as f32 + 0.02 * s, r34.y0 as f32 + 0.02 * s, 0.6),
            &mut doc,
            &layout,
            &prefs,
        );
        for row in 0..34 {
            let v = 0.02 + (row as f32 / 33.0) * 0.96;
            let (u0, u1) = if row % 2 == 0 { (0.02, 0.98) } else { (0.98, 0.02) };
            g100.extend(StrokePoint::new(r34.x0 as f32 + u0 * s, r34.y0 as f32 + v * s, 0.6), &mut doc, &layout, &prefs);
            g100.extend(StrokePoint::new(r34.x0 as f32 + u1 * s, r34.y0 as f32 + v * s, 0.6), &mut doc, &layout, &prefs);
        }
        g100.finish(&mut doc, &layout, &prefs);
        assert_eq!(
            doc.cell(3, 4),
            CellState::Filled,
            "full edge-to-edge coloring must snap at 100%!"
        );
    }

    #[test]
    fn full_clean_refresh_is_never_downgraded_by_hover_pan_or_zoom_and_sliders_work() {
        use crate::app::{Screen, SumiApp};
        use crate::render::{PrefKeypad, PrefsTab, RefreshKind, Renderer, SliderTarget};

        let tmp = std::env::temp_dir().join("sumi_test_refresh_and_sliders");
        let _ = std::fs::remove_dir_all(&tmp);
        let mut app = SumiApp::new(tmp.clone());
        let mut renderer = Renderer::new();
        let _ = app.render_if_needed(&mut renderer);

        // 1. Opening a puzzle followed IMMEDIATELY by PenHover in the same event batch MUST stay FullClean!
        app.open_puzzle(1);
        let lay = app.current_layout().unwrap();
        let (cx, cy) = lay.cell_center(2, 2);
        app.on_pen_hover(Some((cx, cy)));
        let req = app.render_if_needed(&mut renderer).expect("open_puzzle refresh");
        assert_eq!(
            req.kind,
            RefreshKind::FullClean,
            "PenHover immediately after open_puzzle MUST NOT downgrade FullClean!"
        );

        // 2. Pinch zoom + pan in the same frame MUST stay at least CleanPartial, and ZoomEnd/PanEnd MUST be FullClean!
        app.on_zoom(1.8, cx, cy);
        app.on_pan(24.0, -16.0);
        let req = app.render_if_needed(&mut renderer).expect("zoom refresh");
        assert_eq!(req.kind, RefreshKind::CleanPartial);
        app.on_zoom_end();
        let req = app.render_if_needed(&mut renderer).expect("zoom_end refresh");
        assert_eq!(req.kind, RefreshKind::FullClean);
        app.on_pan(12.0, 12.0);
        let _ = app.render_if_needed(&mut renderer);
        app.on_pan_end();
        let req = app.render_if_needed(&mut renderer).expect("pan_end refresh");
        assert_eq!(req.kind, RefreshKind::FullClean);

        // 3. Settings sliders + numeric keypad clamp cleanly and trigger FullClean refreshes!
        app.screen = Screen::Preferences { return_to_puzzle: None };
        app.prefs_tab = PrefsTab::Pen;
        app.pref_keypad = Some(PrefKeypad {
            target: SliderTarget::FillPercent,
            text: "75".into(),
            fresh: true,
        });
        app.on_text_char('8');
        app.on_text_char('2');
        app.on_text_submit();
        assert_eq!(app.prefs.fill_percent, 82);
        assert!(app.pref_keypad.is_none());
        let req = app.render_if_needed(&mut renderer).expect("keypad apply refresh");
        assert_eq!(req.kind, RefreshKind::FullClean);

        app.pref_keypad = Some(PrefKeypad {
            target: SliderTarget::PencilBoldness,
            text: "0.25".into(),
            fresh: true,
        });
        for ch in "0.65".chars() {
            app.on_text_char(ch);
        }
        app.on_text_submit();
        assert!((app.prefs.nib_boldness_mm - 0.65).abs() < 1e-4);
        assert!((app.prefs.nib_base_px() - 6.2).abs() < 1e-4);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn x_line_grace_allows_border_overshoot_and_mild_row_drift_without_converting_notes() {
        use crate::app::{PhysicalButton, SumiApp};
        use crate::render::Renderer;

        let p = &starter_folio()[1]; // 10x10
        let layout = PuzzleLayout::compute(p, DesignStyle::Instrument);
        let mut doc = PuzzleDoc::new(&p.id, p.width, p.height);
        let prefs = Preferences::default();
        let s = layout.cell_size as f32;

        // 1. Horizontal X swipe overshooting 1.4 cells past the right outer puzzle border!
        let (x_start, y_row2) = layout.cell_center(2, 5);
        let x_overshoot = layout.grid_rect.x1 as f32 + s * 1.4;
        let (mut g1, _) = ActiveGesture::begin(
            ActiveTool::SmartPencil,
            StrokePoint::new(x_start - s * 0.3, y_row2, 0.5),
            &mut doc,
            &layout,
            &prefs,
        );
        for i in 1..=20 {
            let t = i as f32 / 20.0;
            let x = (x_start - s * 0.3) + (x_overshoot - (x_start - s * 0.3)) * t;
            g1.extend(StrokePoint::new(x, y_row2, 0.5), &mut doc, &layout, &prefs);
        }
        g1.finish(&mut doc, &layout, &prefs);
        for c in 5..10 {
            assert_eq!(doc.cell(2, c), CellState::Crossed, "col {} should be X despite right-border overshoot", c);
        }
        assert_eq!(doc.strokes.len(), 0);

        // 2. Long horizontal X swipe in row 6 that briefly wobbles 20% into row 7 mid-swipe!
        let (x0, y_row6) = layout.cell_center(6, 0);
        let (x1, _) = layout.cell_center(6, 8);
        let (mut g2, _) = ActiveGesture::begin(
            ActiveTool::SmartPencil,
            StrokePoint::new(x0, y_row6, 0.5),
            &mut doc,
            &layout,
            &prefs,
        );
        for i in 1..=24 {
            let t = i as f32 / 24.0;
            let x = x0 + (x1 - x0) * t;
            // Brief accidental dip 0.70*s below row 6 center (20% inside row 7!) around i=18..20
            let drift = if (18..=20).contains(&i) { s * 0.70 } else { 0.0 };
            g2.extend(StrokePoint::new(x, y_row6 + drift, 0.5), &mut doc, &layout, &prefs);
        }
        g2.finish(&mut doc, &layout, &prefs);
        for c in 0..=8 {
            assert_eq!(doc.cell(6, c), CellState::Crossed, "row 6 col {} should convert despite brief wobble", c);
            assert_eq!(doc.cell(7, c), CellState::Empty, "neighbor row 7 col {} must stay untouched", c);
        }

        // 3. Margin note drawn mostly outside the grid (in left clues) MUST stay raw graphite!
        let left_clue_x = layout.grid_rect.x0 as f32 - s * 1.8;
        let barely_in_x = layout.grid_rect.x0 as f32 + s * 0.4;
        let (_, y_row4) = layout.cell_center(4, 0);
        let (mut g3, _) = ActiveGesture::begin(
            ActiveTool::SmartPencil,
            StrokePoint::new(left_clue_x, y_row4, 0.5),
            &mut doc,
            &layout,
            &prefs,
        );
        for i in 1..=12 {
            let t = i as f32 / 12.0;
            g3.extend(
                StrokePoint::new(left_clue_x + (barely_in_x - left_clue_x) * t, y_row4, 0.5),
                &mut doc,
                &layout,
                &prefs,
            );
        }
        g3.finish(&mut doc, &layout, &prefs);
        assert_eq!(doc.strokes.len(), 1, "clue-margin line must remain a raw pencil note!");
        assert_eq!(doc.cell(4, 0), CellState::Empty);

        // 4. Single-cell X with slight corner overshoot past square border still snaps cleanly!
        let r88 = layout.cell_rect(8, 8);
        let (mut s1, _) = ActiveGesture::begin(
            ActiveTool::SmartPencil,
            StrokePoint::new(r88.x0 as f32 - 0.12 * s, r88.y0 as f32 - 0.08 * s, 0.5),
            &mut doc,
            &layout,
            &prefs,
        );
        s1.extend(StrokePoint::new(r88.x1 as f32 + 0.12 * s, r88.y1 as f32 + 0.08 * s, 0.5), &mut doc, &layout, &prefs);
        s1.finish(&mut doc, &layout, &prefs);
        let (mut s2, _) = ActiveGesture::begin(
            ActiveTool::SmartPencil,
            StrokePoint::new(r88.x1 as f32 + 0.10 * s, r88.y0 as f32 - 0.08 * s, 0.5),
            &mut doc,
            &layout,
            &prefs,
        );
        s2.extend(StrokePoint::new(r88.x0 as f32 - 0.10 * s, r88.y1 as f32 + 0.08 * s, 0.5), &mut doc, &layout, &prefs);
        s2.finish(&mut doc, &layout, &prefs);
        assert_eq!(doc.cell(8, 8), CellState::Crossed);

        // 5. FillBlack chisel sweep grazing outer 4% edge of adjacent row does NOT paint stray square!
        let r1 = layout.cell_rect(0, 1);
        let (f1, _) = ActiveGesture::begin(
            ActiveTool::FillBlack,
            StrokePoint::new(r1.x0 as f32 + 0.5 * s, r1.y1 as f32 - 0.03 * s, 0.6),
            &mut doc,
            &layout,
            &prefs,
        );
        f1.finish(&mut doc, &layout, &prefs);
        assert_eq!(doc.cell(0, 1), CellState::Empty, "grazing outer 3% border should not false-fill");

        // 6. Orphan ButtonUp (e.g., releasing page-turn button used to wake from sleep) MUST NOT Undo!
        let tmp = std::env::temp_dir().join("sumi_test_orphan_wake_btn");
        let _ = std::fs::remove_dir_all(&tmp);
        let mut app = SumiApp::new(tmp.clone());
        let mut renderer = Renderer::new();
        app.open_puzzle(0);
        let lay0 = app.current_layout().unwrap();
        let (cx, cy) = lay0.cell_center(0, 0);
        app.on_pen_down(cx, cy, 0.6, false, false, &mut renderer);
        app.on_pen_up();
        assert_eq!(app.docs[0].strokes.len(), 1);
        // Orphan ButtonUp with no preceding ButtonDown (as happens after waking via page-turn button)
        app.on_button_up(PhysicalButton::Top, 5000);
        app.tick(5500);
        assert_eq!(app.docs[0].strokes.len(), 1, "orphan wake button release must NOT trigger Undo!");

        // 7. Re-opening an already-solved puzzle greets the user with the Puzzle Solved card first!
        app.docs[0].solved = true;
        app.open_puzzle(0);
        assert!(app.is_puzzle_solved_modal_open(0));

        // 8. Raw pencil note settles with a tight partial CleanPartial rect (not a 6.37 MB full-page blit!)
        app.open_puzzle(1);
        let _ = app.render_if_needed(&mut renderer);
        let lay1 = app.current_layout().unwrap();
        let (px, py) = lay1.cell_center(4, 4);
        app.on_pen_down(px, py, 0.5, false, false, &mut renderer);
        app.on_pen_move(px + 20.0, py + 10.0, 0.5, &mut renderer);
        app.on_pen_up();
        let req = app.render_if_needed(&mut renderer).expect("pen-up settle");
        assert_eq!(req.kind, crate::render::RefreshKind::CleanPartial);
        assert!(
            req.rect.width() < 300 && req.rect.height() < 300,
            "expected tight partial E-Ink rect, got {:?}",
            req.rect
        );

        // 9. Solving a puzzle in red-pencil Trial mode auto-commits the winning branch to crisp solid black!
        app.docs[0].clear_all();
        app.docs[0].solved = false;
        app.open_puzzle(0);
        app.docs[0].start_trial();
        let sol = app.puzzles[0].solution.clone();
        let mut last_fill = None;
        for (i, &b) in sol.iter().enumerate() {
            if b {
                last_fill = Some(i);
            }
        }
        let last_idx = last_fill.unwrap();
        for (i, &b) in sol.iter().enumerate() {
            if b && i != last_idx {
                app.docs[0].cells[i] = CellState::TrialFilled;
            }
        }
        let lr = last_idx / app.puzzles[0].width;
        let lc = last_idx % app.puzzles[0].width;
        let lay0 = app.current_layout().unwrap();
        let (fx, fy) = lay0.cell_center(lr, lc);
        // Use flat back/tail (FillBlack) to fill the final square while in Trial mode!
        app.on_pen_down(fx, fy, 0.7, false, true, &mut renderer);
        app.on_pen_up();
        assert!(app.docs[0].solved);
        assert!(
            !app.docs[0].has_trial_content(),
            "winning Trial solve should auto-commit to crisp solid black ink!"
        );
        assert!(app.is_puzzle_solved_modal_open(0));

        // 10. Hovering across a row updates ONLY the tiny top column-border strip (not 6.37 MB full screen!)
        app.open_puzzle(1);
        let _ = app.render_if_needed(&mut renderer);
        let lay1 = app.current_layout().unwrap();
        let (hx0, hy0) = lay1.cell_center(3, 2);
        let (hx1, _) = lay1.cell_center(3, 3);
        app.on_pen_hover(Some((hx0, hy0)));
        let _ = app.render_if_needed(&mut renderer);
        app.on_pen_hover(Some((hx1, hy0)));
        let hreq = app.render_if_needed(&mut renderer).expect("hover tick update");
        assert_eq!(hreq.kind, crate::render::RefreshKind::FastMono);
        assert!(
            hreq.rect.height() <= 24 && hreq.rect.width() < 260,
            "horizontal hover should only blit tiny top tick strip, got {:?}",
            hreq.rect
        );

        // 11. Large 50x40 postcard puzzle fits completely inside 1264x1680 at 1.0x without clipping!
        let big_rows = vec!["#...".repeat(12) + "#."; 40];
        let big_refs: Vec<&str> = big_rows.iter().map(|s| s.as_str()).collect();
        let big = Puzzle::from_pattern("big-50x40", 99, "Postcard", "Test", 5, &big_refs);
        let big_lay = PuzzleLayout::compute(&big, DesignStyle::Instrument);
        assert!(
            big_lay.grid_rect.x1 <= crate::layout::PAGE_W as i32
                && big_lay.grid_rect.y1 <= crate::layout::PAGE_H as i32,
            "50x40 puzzle overflowed screen bounds: {:?}",
            big_lay.grid_rect
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn grid_space_strokes_survive_portrait_landscape_rotation_and_migrate_legacy_sheets() {
        use crate::layout::{Orientation, ScreenSize};
        use crate::prefs::RotationMode;
        use crate::stroke::Stroke;

        let p = &starter_folio()[2]; // 10x10
        let lay_p = PuzzleLayout::compute_for(p, DesignStyle::Instrument, ScreenSize::PORTRAIT);
        let lay_l = PuzzleLayout::compute_for(p, DesignStyle::Instrument, ScreenSize::LANDSCAPE);
        assert!(lay_l.grid_rect.x1 <= ScreenSize::LANDSCAPE.w as i32);
        assert!(lay_l.grid_rect.y1 <= ScreenSize::LANDSCAPE.h as i32);

        // 1. Draw a raw pencil note centered on cell (4, 6) in Portrait, verify its canonical grid coords,
        //    then project it back into Landscape and assert it lands on cell (4, 6)'s center in Landscape!
        let mut doc = PuzzleDoc::new(&p.id, p.width, p.height);
        assert!(doc.grid_space);
        let prefs = Preferences::default();
        let (px, py) = lay_p.cell_center(4, 6);
        let (mut g, _) = ActiveGesture::begin(
            ActiveTool::SmartPencil,
            StrokePoint::new(px - 6.0, py, 0.5),
            &mut doc,
            &lay_p,
            &prefs,
        );
        g.extend(StrokePoint::new(px + 6.0, py, 0.5), &mut doc, &lay_p, &prefs);
        g.finish(&mut doc, &lay_p, &prefs);
        assert_eq!(doc.strokes.len(), 1);

        let mid_pt = doc.strokes[0].points[0];
        assert!(
            (mid_pt.x - 6.5).abs() < 0.25 && (mid_pt.y - 4.5).abs() < 0.1,
            "expected grid coords near (6.5, 4.5), got ({}, {})",
            mid_pt.x,
            mid_pt.y
        );
        let (lpx, lpy) = lay_l.grid_to_page(mid_pt.x, mid_pt.y);
        assert_eq!(
            lay_l.page_to_cell(lpx, lpy),
            Some((4, 6)),
            "grid-space note must land on exact same cell (4, 6) after Portrait->Landscape rotation!"
        );

        // 2. Legacy Portrait pixel-space sheet (`grid_space: false`) migrates once on load
        let mut legacy = PuzzleDoc::new(&p.id, p.width, p.height);
        legacy.grid_space = false;
        let (cx, cy) = lay_p.cell_center(7, 2);
        let legacy_stroke = Stroke::new(1, StrokePoint::new(cx, cy, 0.6), 2.0, false);
        legacy.strokes.push(legacy_stroke);
        assert!(legacy.ensure_grid_space(p, DesignStyle::Instrument));
        assert!(legacy.grid_space);
        assert!(!legacy.ensure_grid_space(p, DesignStyle::Instrument), "migration must be idempotent");
        let mig = legacy.strokes[0].points[0];
        assert!((mig.x - 2.5).abs() < 0.05 && (mig.y - 7.5).abs() < 0.05);

        // 3. RotationMode gating across all 4 orientations
        assert!(RotationMode::AutoAll4.allows(Orientation::Ur));
        assert!(RotationMode::AutoAll4.allows(Orientation::Cw));
        assert!(RotationMode::AutoAll4.allows(Orientation::Ud));
        assert!(RotationMode::AutoAll4.allows(Orientation::Ccw));
        assert!(RotationMode::PortraitOnly.allows(Orientation::Ur));
        assert!(RotationMode::PortraitOnly.allows(Orientation::Ud));
        assert!(!RotationMode::PortraitOnly.allows(Orientation::Cw));
        assert!(RotationMode::LandscapeOnly.allows(Orientation::Cw));
        assert!(RotationMode::LandscapeOnly.allows(Orientation::Ccw));
        assert!(!RotationMode::LandscapeOnly.allows(Orientation::Ur));
        assert!(!RotationMode::Locked.allows(Orientation::Cw));
    }

    #[test]
    fn active_timer_pauses_on_idle_and_menu_clamps_suspend_and_refreshes_chrome_per_minute() {
        use crate::app::SumiApp;
        use crate::prefs::ClockMode;
        use crate::render::{RefreshKind, Renderer};
        use crate::stats::{LocalDateTime, IDLE_AUTO_PAUSE_MS};

        let tmp = std::env::temp_dir().join("sumi_test_timer_clock");
        let _ = std::fs::remove_dir_all(&tmp);
        let mut app = SumiApp::new(tmp.clone());
        let mut renderer = Renderer::new();
        app.set_local_time(LocalDateTime::from_ymd_hms(2026, 12, 20, 14, 30, 0));

        // Open puzzle #1 and simulate 10 seconds of active solving (1s steps).
        app.open_puzzle(1);
        let _ = app.render_if_needed(&mut renderer);
        let mut t = 1_000u64;
        app.tick(t);
        for _ in 0..10 {
            t += 1_000;
            app.tick(t);
        }
        assert_eq!(app.docs[1].elapsed_secs, 10, "should accrue 10s of active solve time");

        // Simulate a 10-minute kernel suspend jump in a single tick -> clamped to <= 2s!
        let before_jump = app.docs[1].elapsed_secs;
        t += 600_000;
        app.tick(t);
        assert!(
            app.docs[1].elapsed_secs <= before_jump + 2,
            "single large suspend dt must NOT inflate active timer (got {} -> {})",
            before_jump,
            app.docs[1].elapsed_secs
        );

        // Now after IDLE_AUTO_PAUSE_MS with zero user input, timer MUST stay paused!
        let paused_secs = app.docs[1].elapsed_secs;
        for _ in 0..5 {
            t += 1_000;
            app.tick(t);
        }
        assert_eq!(app.docs[1].elapsed_secs, paused_secs, "idle auto-pause must freeze solve timer");

        // Touching/pen resumes the timer immediately!
        let lay = app.current_layout().unwrap();
        let (cx, cy) = lay.cell_center(0, 0);
        app.on_pen_hover(Some((cx, cy)));
        let _ = app.render_if_needed(&mut renderer);
        app.tick(t); // re-establishes active baseline at `t`
        for _ in 0..5 {
            t += 1_000;
            app.tick(t);
        }
        assert_eq!(
            app.docs[1].elapsed_secs,
            paused_secs + 5,
            "activity after idle pause must resume solve timer cleanly"
        );
        // Advance right past IDLE_AUTO_PAUSE_MS via steady 1s ticks without input -> must freeze cleanly!
        let pre_idle = app.docs[1].elapsed_secs;
        for _ in 0..((IDLE_AUTO_PAUSE_MS / 1_000) + 10) {
            t += 1_000;
            app.tick(t);
        }
        assert!(
            app.docs[1].elapsed_secs <= pre_idle + (IDLE_AUTO_PAUSE_MS / 1_000),
            "timer should auto-pause at 90s of inactivity (pre={}, now={})",
            pre_idle,
            app.docs[1].elapsed_secs
        );

        // Minute boundary triggers ONLY a tight partial CleanPartial refresh on the chrome bar!
        app.prefs.clock_mode = ClockMode::H24;
        app.prefs.show_timer = true;
        app.set_local_time(LocalDateTime::from_ymd_hms(2026, 12, 20, 14, 31, 0));
        t += 1_000;
        app.tick(t);
        let req = app
            .render_if_needed(&mut renderer)
            .expect("minute rollover must refresh header chrome");
        assert_eq!(req.kind, RefreshKind::CleanPartial);
        assert!(
            req.rect.height() <= 100,
            "minute clock/timer tick must only refresh thin chrome strip, got {:?}",
            req.rect
        );

        // Wall-clock formatting modes
        let dt_pm = LocalDateTime::from_ymd_hms(2026, 12, 20, 14, 5, 0);
        assert_eq!(dt_pm.format_clock(ClockMode::H24), Some("14:05".into()));
        assert_eq!(dt_pm.format_clock(ClockMode::H12), Some("2:05 PM".into()));
        assert_eq!(dt_pm.format_clock(ClockMode::Off), None);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn stats_ledger_deduplicates_solves_tracks_pure_personal_bests_and_exact_streaks() {
        use crate::stats::{LocalDateTime, SizeBand, StatsLedger, StatsScope};

        let tmp = std::env::temp_dir().join("sumi_test_stats_ledger.json");
        let _ = std::fs::remove_file(&tmp);

        let mut ledger = StatsLedger::default();
        let p10a = &starter_folio()[1]; // 10x10
        let p10b = &starter_folio()[2]; // 10x10

        let d1 = LocalDateTime::from_ymd_hms(2026, 12, 18, 20, 0, 0);
        let d2 = LocalDateTime::from_ymd_hms(2026, 12, 19, 21, 0, 0);
        let d3 = LocalDateTime::from_ymd_hms(2026, 12, 20, 14, 0, 0);

        let mut doc_a = PuzzleDoc::new(&p10a.id, p10a.width, p10a.height);
        doc_a.elapsed_secs = 300;
        doc_a.checks_used = 1; // NOT pure
        let out1 = ledger.record_solve(p10a, &doc_a, 1000, &d1.date_key());
        assert!(!out1.pure_solve);
        assert!(!out1.new_best, "first solve in band sets baseline without claiming NEW BEST");

        // Second puzzle in same 10x10 band solved faster and with 0 checks -> PURE + NEW BEST!
        let mut doc_b = PuzzleDoc::new(&p10b.id, p10b.width, p10b.height);
        doc_b.elapsed_secs = 210;
        doc_b.checks_used = 0;
        let out2 = ledger.record_solve(p10b, &doc_b, 2000, &d2.date_key());
        assert!(out2.pure_solve);
        assert!(out2.new_best);

        // Re-solving p10a faster on day 3 MUST deduplicate unique_solved (= 2) while upgrading best & pure!
        doc_a.elapsed_secs = 180;
        doc_a.checks_used = 0;
        let out3 = ledger.record_solve(p10a, &doc_a, 3000, &d3.date_key());
        assert!(out3.pure_solve);
        assert!(out3.new_best);

        // Save + reload from disk cleanly
        ledger.save_durable(&tmp);
        let reloaded = StatsLedger::load_or_default(&tmp);
        let sum = reloaded.summarize(StatsScope::AllTime, &d3);
        assert_eq!(sum.unique_solved, 2, "re-solving same puzzle must NOT inflate unique solved count");
        assert_eq!(sum.total_completions, 3);
        assert_eq!(sum.pure_count, 2);
        assert_eq!(sum.pure_pct, 100);
        assert_eq!(sum.current_streak, 3, "3 consecutive days 18/19/20 Dec = 3-day streak");
        assert_eq!(sum.longest_streak, 3);

        let band_10 = sum.band_rows.iter().find(|b| b.band == SizeBand::Small).unwrap();
        assert_eq!(band_10.solved, 2);
        assert_eq!(band_10.best_secs, Some(180));
        assert_eq!(sum.activity_84.len(), 84);

        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn starter_folio_folders_clean_home_view_and_live_timer_updates_chrome_only() {
        use crate::app::{SumiApp, CARD_LONG_PRESS_MS};
        use crate::library::{build_library_items, LibraryItem, STARTER_FOLDER_NAME};
        use crate::prefs::TimerMode;
        use crate::render::{RefreshKind, Renderer};
        use crate::stats::BatteryStatus;

        let tmp = std::env::temp_dir().join("sumi_test_folders_and_live_timer");
        let _ = std::fs::remove_dir_all(&tmp);
        let mut app = SumiApp::new(tmp.clone());
        let mut renderer = Renderer::new();

        // 1. Fresh install puts all built-in puzzles into "Starter Folio" so root stays ultra-clean!
        let root_items = build_library_items(&app.puzzles, &app.docs, &app.meta, &app.local_query);
        assert_eq!(
            root_items,
            vec![LibraryItem::Folder(STARTER_FOLDER_NAME.into())],
            "unfiltered Home root should display only the Starter Folio folder card initially"
        );

        // 2. Long-pressing the Folder Card enters Manage Mode with the folder selected!
        let _ = app.render_if_needed(&mut renderer);
        app.sync_clock_ms(1_000);
        app.on_pen_down(200.0, 260.0, 0.7, false, false, &mut renderer);
        app.tick(1_000);
        app.tick(1_000 + CARD_LONG_PRESS_MS + 20);
        app.on_pen_up();
        assert!(app.manage_mode);
        assert!(app.selected_folders.contains(STARTER_FOLDER_NAME));

        // 3. Default LiveSeconds timer ticks every second via FastMono chrome-only strip
        app.prefs.timer_mode = TimerMode::LiveSeconds;
        app.set_battery_status(Some(BatteryStatus {
            percent: 78,
            charging: true,
        }));
        app.open_puzzle(1);
        let _ = app.render_if_needed(&mut renderer);
        app.tick(10_000); // baseline
        app.tick(11_000); // +1 second!
        assert_eq!(app.docs[1].elapsed_secs, 1);
        let req = app
            .render_if_needed(&mut renderer)
            .expect("live timer second tick must trigger fast chrome refresh");
        assert_eq!(req.kind, RefreshKind::FastMono);
        assert!(
            req.rect.height() <= 100,
            "live second tick must refresh ONLY thin chrome bar, got {:?}",
            req.rect
        );

        // 4. QuietMinutes mode sleeps up to 60s between polls instead of waking at 1 Hz!
        app.prefs.timer_mode = TimerMode::QuietMinutes;
        let poll_ms = app.next_poll_timeout_ms(11_000);
        assert!(
            poll_ms >= 10_000 || app.local_time.second >= 50,
            "QuietMinutes mode should sleep until minute boundary instead of 1000ms (got {})",
            poll_ms
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn live_timer_counts_continuously_until_idle_pause_and_auto_sleep_triggers() {
        use crate::app::SumiApp;
        use crate::prefs::{AutoSleep, ClockMode, TimerMode};
        use crate::render::{RefreshKind, Renderer};
        use crate::stats::{LocalDateTime, IDLE_AUTO_PAUSE_MS};

        let tmp = std::env::temp_dir().join("sumi_test_live_continuous_and_auto_sleep");
        let _ = std::fs::remove_dir_all(&tmp);
        let mut app = SumiApp::new(tmp.clone());
        let mut renderer = Renderer::new();

        app.prefs.timer_mode = TimerMode::LiveSeconds;
        app.prefs.clock_mode = ClockMode::Off;
        app.prefs.auto_sleep = AutoSleep::Min5;
        app.set_local_time(LocalDateTime {
            year: 2026,
            month: 12,
            day: 20,
            hour: 14,
            minute: 0,
            second: 0,
            weekday: 0,
        });

        app.open_puzzle(1);
        let _ = app.render_if_needed(&mut renderer);
        app.sync_clock_ms(1_000);
        app.tick(1_000);

        // Keeps counting every second on exact 1.000s boundaries even while staring at clues
        assert_eq!(app.next_poll_timeout_ms(1_350), 650);
        assert_eq!(app.next_poll_timeout_ms(5_000), 1_000);
        assert_eq!(app.next_poll_timeout_ms(31_000), 1_000);
        app.tick(2_000);
        let sec_req = app
            .render_if_needed(&mut renderer)
            .expect("continuous LiveSeconds must refresh chrome on each second");
        assert_eq!(sec_req.kind, RefreshKind::FastMono);

        // Past IDLE_AUTO_PAUSE_MS (90 s) -> pauses cleanly and stops 1 Hz polling!
        let idle_ms = 1_000 + IDLE_AUTO_PAUSE_MS + 1_000;
        let poll_idle = app.next_poll_timeout_ms(idle_ms);
        assert!(
            poll_idle >= 30_000,
            "LiveSeconds must stop 1 Hz polling once idle-paused (got {} ms)",
            poll_idle
        );

        // Physical presence (hover / canvas touch / rotation) resets Auto-Sleep without keeping 1 Hz solve timer running
        app.note_wake_activity(1_000 + 3 * 60_000);
        assert!(!app.should_auto_sleep(1_000 + 5 * 60_000));
        // 5 min after last wake activity -> MUST trigger auto-sleep
        assert!(app.should_auto_sleep(1_000 + 8 * 60_000));

        // After wake_from_sleep, auto-sleep timer resets cleanly
        app.sync_clock_ms(1_000 + 8 * 60_000);
        app.wake_from_sleep();
        app.tick(1_000 + 8 * 60_000);
        assert!(!app.should_auto_sleep(1_000 + 8 * 60_000 + 10_000));

        // AutoSleep::Off never sleeps
        app.prefs.auto_sleep = AutoSleep::Off;
        assert!(!app.should_auto_sleep(100_000_000));

        // 180-degree flip (same screen dimensions 1264x1680 -> 1264x1680) MUST still force FullClean!
        let _ = app.render_if_needed(&mut renderer);
        assert!(app.render_if_needed(&mut renderer).is_none());
        app.on_orientation_changed(crate::layout::ScreenSize::PORTRAIT, &mut renderer);
        let flip_req = app
            .render_if_needed(&mut renderer)
            .expect("180-degree same-size orientation flip must trigger FullClean repaint");
        assert_eq!(flip_req.kind, crate::render::RefreshKind::FullClean);

        // Diagonal hover must emit TWO tiny disjoint border strips instead of one huge bounding box over the grid!
        let lay = app.current_layout().unwrap();
        let (x1, y1) = lay.cell_center(4, 4);
        let (x2, y2) = lay.cell_center(7, 7);
        app.on_pen_hover(Some((x1, y1)));
        let h1 = app.render_if_needed(&mut renderer).expect("initial hover tick");
        assert!(h1.extra_rect.is_some(), "diagonal/initial hover should split row & col strips");
        app.on_pen_hover(Some((x2, y2)));
        let h2 = app.render_if_needed(&mut renderer).expect("diagonal hover tick");
        assert!(h2.extra_rect.is_some(), "diagonal hover should keep row & col strips separate");
        assert!(
            h2.rect.width() <= 32 || h2.rect.height() <= 32,
            "primary hover strip must stay narrow along border, got {:?}",
            h2.rect
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn backup_recovery_per_tab_resets_and_low_battery_guard_work() {
        use crate::app::SumiApp;
        use crate::prefs::{AutoSleep, ColorTheme, FrontlightState, PenHardware, Preferences};
        use crate::stats::BatteryStatus;

        let tmp = std::env::temp_dir().join("sumi_test_ground_functionality");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        // 1. Atomic backup recovery for Preferences & PuzzleDoc when primary JSON is corrupted
        let prefs_path = tmp.join("preferences.json");
        let prefs = Preferences {
            pen_hardware: PenHardware::MetapenM2,
            color_theme: ColorTheme::BlueprintIndigo,
            auto_sleep: AutoSleep::Min15,
            sleep_cover_enabled: false,
            ..Default::default()
        };
        assert!(!prefs.edge_frontlight_swipe, "left-edge frontlight swipe must default OFF");
        prefs.save(&prefs_path).unwrap();
        assert!(crate::backup_path(&prefs_path).exists());

        // Corrupt primary file (simulating FAT32 interruption) -> loader recovers from .bak
        std::fs::write(&prefs_path, b"\x00\x00CORRUPTED{").unwrap();
        let recovered = Preferences::load_or_default(&prefs_path);
        assert_eq!(recovered.pen_hardware, PenHardware::MetapenM2);
        assert_eq!(recovered.color_theme, ColorTheme::BlueprintIndigo);
        assert_eq!(recovered.auto_sleep, AutoSleep::Min15);
        assert!(!recovered.sleep_cover_enabled);

        let sheet_path = tmp.join("sheets").join("test-bak.json");
        let mut doc = PuzzleDoc::new("test-bak", 5, 5);
        doc.cells[0] = CellState::Filled;
        doc.elapsed_secs = 123;
        doc.save_durable(&sheet_path).unwrap();
        std::fs::write(&sheet_path, b"not-json").unwrap();
        let recovered_doc = PuzzleDoc::load_or_new(&sheet_path, "test-bak", 5, 5);
        assert_eq!(recovered_doc.cells[0], CellState::Filled);
        assert_eq!(recovered_doc.elapsed_secs, 123);

        // 2. Per-tab Settings resets leave other tabs untouched
        let mut p2 = recovered.clone();
        p2.edge_frontlight_swipe = true;
        p2.reset_pen_defaults();
        assert_eq!(p2.pen_hardware, PenHardware::KoboStylus2);
        assert_eq!(p2.color_theme, ColorTheme::BlueprintIndigo);
        assert_eq!(p2.auto_sleep, AutoSleep::Min15);
        assert!(!p2.sleep_cover_enabled);
        assert!(p2.edge_frontlight_swipe);

        p2.reset_buttons_defaults();
        assert!(p2.sleep_cover_enabled);
        assert!(!p2.edge_frontlight_swipe);
        assert_eq!(p2.color_theme, ColorTheme::BlueprintIndigo);

        // 3. Low-battery (<=10% discharging) forces battery badge visible even if show_battery=false
        let mut app = SumiApp::new(tmp.clone());
        app.prefs.show_battery = false;
        app.set_battery_status(Some(BatteryStatus {
            percent: 42,
            charging: false,
        }));
        assert!(app.visible_battery().is_none());

        app.set_battery_status(Some(BatteryStatus {
            percent: 10,
            charging: false,
        }));
        assert_eq!(
            app.visible_battery(),
            Some(BatteryStatus {
                percent: 10,
                charging: false
            })
        );

        // Plugging into charger clears the forced low-battery alert when show_battery=false
        app.set_battery_status(Some(BatteryStatus {
            percent: 10,
            charging: true,
        }));
        assert!(app.visible_battery().is_none());

        // 4. Frontlight adjustment clamps 0..=100 and signals hardware update
        app.set_frontlight_state(FrontlightState {
            brightness: 20,
            warmth: 40,
            has_warmth: true,
        });
        assert!(app.take_frontlight_update().is_none());
        assert!(app.adjust_frontlight_brightness(15));
        let fl = app.take_frontlight_update().expect("frontlight update");
        assert_eq!(fl.brightness, 35);
        assert_eq!(fl.warmth, 40);

        // 5. Partial Frontlight modal refresh blits ONLY the modal box (not full 1264x1680)
        let mut renderer = crate::render::Renderer::new();
        let _ = app.render_if_needed(&mut renderer);
        app.frontlight_modal_open = true;
        let _ = app.render_if_needed(&mut renderer);
        assert!(app.adjust_frontlight_brightness(5));
        let fl_req = app
            .render_if_needed(&mut renderer)
            .expect("frontlight modal brightness step should schedule partial blit");
        assert_eq!(fl_req.kind, crate::render::RefreshKind::CleanPartial);
        assert!(
            fl_req.rect.width() <= 740 && fl_req.rect.height() <= 470,
            "frontlight update should stay bounded to modal rect, got {:?}",
            fl_req.rect
        );
        app.frontlight_modal_open = false;

        // 6. clear_solved_history_and_orphans preserves active .bak and deletes orphan .json + .bak
        let sheets_dir = tmp.join("sheets");
        std::fs::create_dir_all(&sheets_dir).unwrap();
        let active_id = app.puzzles[0].id.clone();
        std::fs::write(sheets_dir.join(format!("{}.json", active_id)), b"{}").unwrap();
        std::fs::write(sheets_dir.join(format!("{}.json.bak", active_id)), b"{}").unwrap();
        std::fs::write(sheets_dir.join("orphan-99.json"), b"{}").unwrap();
        std::fs::write(sheets_dir.join("orphan-99.json.bak"), b"{}").unwrap();
        let mut active_set = std::collections::HashSet::new();
        active_set.insert(active_id.clone());
        let removed = app.meta.clear_solved_history_and_orphans(&tmp, &active_set);
        // Removes test-bak.{json,json.bak} from step 1 + orphan-99.{json,json.bak}, keeping active_id.{json,json.bak}
        assert_eq!(removed, 4);
        assert!(sheets_dir.join(format!("{}.json", active_id)).exists());
        assert!(sheets_dir.join(format!("{}.json.bak", active_id)).exists());
        assert!(!sheets_dir.join("orphan-99.json").exists());
        assert!(!sheets_dir.join("orphan-99.json.bak").exists());

        // 7. Sideloaded subfolder puzzle can be explicitly moved to Unsorted
        let mut disk_pz = app.puzzles[0].clone();
        disk_pz.id = "disk-sub-01".into();
        disk_pz.disk_folder = Some("Animals".into());
        assert_eq!(app.meta.folder_of(&disk_pz), Some("Animals"));
        app.meta.assign_folder_for(&disk_pz, None);
        assert_eq!(app.meta.folder_of(&disk_pz), None);
        app.meta.assign_folder_for(&disk_pz, Some("Favorites"));
        assert_eq!(app.meta.folder_of(&disk_pz), Some("Favorites"));

        // 8. PuzzleDoc::clear_all resets elapsed_secs & checks_used even with 0 marked cells
        let mut timed_only = PuzzleDoc::new("timed-only", 5, 5);
        timed_only.elapsed_secs = 240;
        timed_only.checks_used = 2;
        assert!(timed_only.clear_all());
        assert_eq!(timed_only.elapsed_secs, 0);
        assert_eq!(timed_only.checks_used, 0);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn library_bak_recovery_uppercase_non_removal_sticky_clues_and_trial_exit_work() {
        use crate::app::SumiApp;
        use crate::layout::{PuzzleLayout, ScreenSize, Viewport};
        use crate::online::{load_local_library, remove_library_puzzle_file, save_library_puzzle};
        use crate::render::Renderer;

        let tmp = std::env::temp_dir().join("sumi_test_deep_fixes");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(tmp.join("library").join("Animals")).unwrap();
        std::fs::create_dir_all(tmp.join("library").join("Favorites")).unwrap();

        // 1. Downloaded library JSON recovers from .bak when primary file is corrupted
        let mut pz = starter_folio()[0].clone();
        pz.id = "webpbn-9999".into();
        pz.built_in = false;
        pz.number = 10;
        save_library_puzzle(&tmp, &pz).unwrap();
        let primary = tmp.join("library").join("0010_webpbn-9999.json");
        assert!(crate::backup_path(&primary).exists());
        std::fs::write(&primary, b"\x00CORRUPT").unwrap();
        let loaded = load_local_library(&tmp, 1);
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].id, "webpbn-9999");

        // Removing the downloaded puzzle removes both primary .json and .json.bak
        remove_library_puzzle_file(&tmp, "webpbn-9999", None);
        assert!(!primary.exists());
        assert!(!crate::backup_path(&primary).exists());

        // 2. Uppercase .NON + duplicate filenames across subfolders + lazy solution computation
        let non_text = "title Cross\nwidth 3\nheight 3\nrows\n1\n3\n1\ncolumns\n1\n3\n1\n";
        let f1 = tmp.join("library").join("Animals").join("CAT.NON");
        let f2 = tmp.join("library").join("Favorites").join("cat.non");
        std::fs::write(&f1, non_text).unwrap();
        std::fs::write(&f2, non_text).unwrap();

        let mut loaded_nons = load_local_library(&tmp, 1);
        assert_eq!(loaded_nons.len(), 2, "duplicate filenames in different subfolders must both load");
        assert!(loaded_nons[0].solution.is_empty(), "goal-less .non should defer solver until open");
        loaded_nons[0].ensure_solution_computed();
        assert!(loaded_nons[0].has_answer_key());

        // Removing Animals/CAT.NON deletes ONLY Animals/CAT.NON (case-insensitively) and keeps Favorites/cat.non
        let animals_p = loaded_nons
            .iter()
            .find(|p| p.disk_folder.as_deref() == Some("Animals"))
            .unwrap();
        remove_library_puzzle_file(&tmp, &animals_p.id, animals_p.disk_folder.as_deref());
        assert!(!f1.exists(), "uppercase .NON file must be deleted cleanly");
        assert!(f2.exists(), "same-named .non in another folder must stay intact");

        // 3. Sticky clue strip blocks stylus drawing into hidden cells underneath when zoomed & panned
        let mut app = SumiApp::new(tmp.clone());
        let mut renderer = Renderer::new();
        app.open_puzzle(1);
        let lay = PuzzleLayout::compute_for(&app.puzzles[1], app.prefs.design_style, ScreenSize::PORTRAIT);
        app.viewport = Viewport {
            zoom: 2.5,
            pan_x: lay.grid_rect.x0 as f32 + 120.0,
            pan_y: lay.grid_rect.y0 as f32 + 120.0,
        };
        let (sl, st, _, _, _) =
            Renderer::sticky_clue_strips(&app.puzzles[1], &lay, app.viewport, lay.body_clip());
        let left_r = sl.expect("left sticky strip should be active");
        assert!(st.is_some(), "top sticky strip should be active");
        let strokes_before = app.docs[1].strokes.len();
        app.on_pen_down(
            (left_r.x0 + 20) as f32,
            (left_r.y0 + 180) as f32,
            0.6,
            false,
            false,
            &mut renderer,
        );
        app.on_pen_up();
        assert_eq!(app.docs[1].strokes.len(), strokes_before);

        // 4. Empty Trial exit cleanly exits Trial mode (and Top button dismisses open Menu first!)
        app.docs[1].start_trial();
        assert!(app.docs[1].trial_active);
        app.viewport.reset();
        app.menu_open = true;
        let _ = app.render_if_needed(&mut renderer);
        app.prefs.top_button_tap = crate::prefs::ButtonTapAction::ToggleTrial;
        app.prefs.top_button_double_tap = crate::prefs::ButtonDoubleTapAction::Disabled;
        app.on_button_down(crate::app::PhysicalButton::Top, 100);
        app.on_button_up(crate::app::PhysicalButton::Top, 140);
        assert!(!app.menu_open, "Top button closes open Menu before acting on puzzle");
        assert!(app.docs[1].trial_active);
        app.on_button_down(crate::app::PhysicalButton::Top, 200);
        app.on_button_up(crate::app::PhysicalButton::Top, 240);
        assert!(!app.docs[1].trial_active);
        assert_eq!(app.docs[1].trial_commits, 0, "exiting empty trial must not increment trial_commits");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn keyboard_symbols_sticky_drag_poster_and_30d_stats() {
        use crate::app::{Screen, SumiApp};
        use crate::history::PuzzleDoc;
        use crate::layout::{PuzzleLayout, ScreenSize, Viewport};
        use crate::prefs::StylusAction;
        use crate::puzzle::Puzzle;
        use crate::render::{KeyboardLayer, OnlineClick, Renderer};
        use crate::stats::{LocalDateTime, StatsLedger, StatsScope};

        let tmp = std::env::temp_dir().join("sumi_kb_sticky_poster_stats_test");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let mut app = SumiApp::new(tmp.clone());
        let mut renderer = Renderer::new();

        // 1. Online keyboard supports Symbols (-, _, ?, =, #) and Uppercase Shift
        app.screen = Screen::Online;
        app.browse_keyboard_open = true;
        app.keyboard_layer = KeyboardLayer::Symbols;
        let sym_hits = renderer.render_online_page(
            &app.browse_query,
            &[],
            &app.puzzles,
            &app.meta,
            None,
            false,
            false,
            true,
            KeyboardLayer::Symbols,
            false,
            None,
        );
        for required in ['-', '_', '?', '=', '#', '&', ':', '/', '.', '@'] {
            assert!(
                sym_hits
                    .iter()
                    .any(|h| h.id == OnlineClick::KeyChar(required)),
                "URL symbols keyboard must include '{}'",
                required
            );
        }
        let upper_hits = renderer.render_online_page(
            &app.browse_query,
            &[],
            &app.puzzles,
            &app.meta,
            None,
            false,
            false,
            true,
            KeyboardLayer::Upper,
            false,
            None,
        );
        assert!(upper_hits.iter().any(|h| h.id == OnlineClick::KeyChar('S')));

        // 2. Dragging a stroke from the visible grid into zoomed sticky_left never marks hidden cells
        app.open_puzzle(1);
        app.prefs.tail_action = StylusAction::FillBlack;
        let lay = PuzzleLayout::compute_for(&app.puzzles[1], app.prefs.design_style, ScreenSize::PORTRAIT);
        app.viewport = Viewport {
            zoom: 2.5,
            pan_x: lay.grid_rect.x0 as f32 + 120.0,
            pan_y: lay.grid_rect.y0 as f32 + 120.0,
        };
        let (sl, st, _, _, _) =
            Renderer::sticky_clue_strips(&app.puzzles[1], &lay, app.viewport, lay.body_clip());
        let left_r = sl.expect("left sticky strip active");
        let top_r = st.expect("top sticky strip active");
        let vis_x = (left_r.x1 + 30) as f32;
        let vis_y = (top_r.y1 + 30) as f32;
        let hidden_x = (left_r.x1 - 30).max(left_r.x0 + 4) as f32;
        let (hpx, hpy) = app.viewport.screen_to_page(hidden_x, vis_y, lay.header_h);
        let hidden_cell = lay.page_to_cell(hpx, hpy).expect("cell hidden under sticky_left");
        assert!(!app.docs[1].cell(hidden_cell.0, hidden_cell.1).is_filled());

        // Start instant-fill on visible cell, then drag across the boundary into sticky_left
        app.on_pen_down(vis_x, vis_y, 0.8, false, true, &mut renderer);
        app.on_pen_move(hidden_x, vis_y, 0.8, &mut renderer);
        app.on_pen_up();
        assert!(
            !app.docs[1].cell(hidden_cell.0, hidden_cell.1).is_filled(),
            "dragging into sticky_left must not modify hidden cell behind clues"
        );

        // Hovering inside sticky_left does not select obscured cell
        app.on_pen_hover(Some((hidden_x, vis_y)));
        assert_eq!(app.hover_page, None);

        // 3. Oversized 90x90 puzzle renders Unsolved Sleep Poster cleanly without overflow/panic
        let huge = Puzzle {
            id: "huge-90".into(),
            number: 99,
            title: "Huge".into(),
            author: String::new(),
            difficulty: 3,
            width: 90,
            height: 90,
            row_clues: vec![vec![1]; 90],
            col_clues: vec![vec![1]; 90],
            solution: Vec::new(),
            quality_rating: None,
            diff_rating: None,
            added_at: 0,
            built_in: false,
            source_url: None,
            disk_folder: None,
        };
        let huge_doc = PuzzleDoc::new(&huge.id, huge.width, huge.height);
        renderer.render_sleep_overlay(&[huge], &[huge_doc], Some(0), &app.prefs);

        // 4. Last30Days total_completions reflects only completions in the last 30 days
        let mut ledger = StatsLedger::default();
        let p = &app.puzzles[0];
        let mut d = PuzzleDoc::new(&p.id, p.width, p.height);
        d.elapsed_secs = 45;
        ledger.record_solve(p, &d, 1_700_000_000, "2026-09-01");
        ledger.record_solve(p, &d, 1_700_001_000, "2026-09-02");
        ledger.record_solve(p, &d, 1_705_000_000, "2026-12-19");
        let today = LocalDateTime::from_ymd_hms(2026, 12, 20, 12, 0, 0);
        let all = ledger.summarize(StatsScope::AllTime, &today);
        let recent = ledger.summarize(StatsScope::Last30Days, &today);
        assert_eq!(all.total_completions, 3);
        assert_eq!(recent.unique_solved, 1);
        assert_eq!(recent.total_completions, 1);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn solved_undo_does_not_double_count_stats_and_buttons_respect_modals() {
        use crate::app::{PhysicalButton, Screen, SumiApp};
        use crate::layout::{PuzzleLayout, ScreenSize};
        use crate::prefs::{ButtonDoubleTapAction, ButtonTapAction, StylusAction};
        use crate::puzzle::CellState;
        use crate::render::Renderer;
        use crate::render_library::FolderPrompt;
        use crate::stats::{LocalDateTime, StatsScope};

        let tmp = std::env::temp_dir().join("sumi_undo_stats_modal_btns_test");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let mut app = SumiApp::new(tmp.clone());
        let mut renderer = Renderer::new();
        let today = LocalDateTime::from_ymd_hms(2026, 12, 20, 12, 0, 0);
        app.set_local_time(today);
        app.prefs.top_button_tap = ButtonTapAction::Undo;
        app.prefs.top_button_double_tap = ButtonDoubleTapAction::Disabled;
        app.prefs.tail_action = StylusAction::FillBlack;

        // 1. Solve puzzle 0 cleanly by filling every solution cell except the last, then filling the last via pen
        app.open_puzzle(0);
        let sol = app.puzzles[0].solution.clone();
        let last_fill = sol.iter().rposition(|&b| b).unwrap();
        for (i, &b) in sol.iter().enumerate() {
            if b && i != last_fill {
                app.docs[0].cells[i] = CellState::Filled;
            }
        }
        let lay = PuzzleLayout::compute_for(&app.puzzles[0], app.prefs.design_style, ScreenSize::PORTRAIT);
        let lr = last_fill / app.puzzles[0].width;
        let lc = last_fill % app.puzzles[0].width;
        let (cx, cy) = lay.cell_center(lr, lc);
        app.on_pen_down(cx, cy, 0.7, false, true, &mut renderer);
        app.on_pen_up();
        assert!(app.docs[0].solved);
        assert!(app.docs[0].solved_recorded);
        assert_eq!(app.stats.summarize(StatsScope::AllTime, &today).total_completions, 1);

        // Pressing Top button while the Puzzle Solved modal is open closes the modal (does NOT Undo behind it!)
        app.on_button_down(PhysicalButton::Top, 100);
        app.on_button_up(PhysicalButton::Top, 140);
        assert!(app.docs[0].solved, "Top button should dismiss Solved modal instead of undoing");

        // Accidental erase of one filled square + Undo must NOT record a second solve
        app.prefs.tail_action = StylusAction::Erase;
        app.on_pen_down(cx, cy, 0.7, false, true, &mut renderer);
        app.on_pen_up();
        assert!(!app.docs[0].solved);
        app.on_button_down(PhysicalButton::Top, 500);
        app.on_button_up(PhysicalButton::Top, 540);
        assert!(app.docs[0].solved);
        assert_eq!(
            app.stats.summarize(StatsScope::AllTime, &today).total_completions,
            1,
            "undoing an accidental erase on a solved sheet must not double-count stats"
        );

        // Accidental Reset + Undo must also NOT record a second solve
        app.docs[0].clear_all();
        assert!(!app.docs[0].solved);
        assert!(!app.docs[0].solved_recorded);
        app.on_button_down(PhysicalButton::Top, 900);
        app.on_button_up(PhysicalButton::Top, 940);
        assert!(app.docs[0].solved);
        assert!(app.docs[0].solved_recorded);
        assert_eq!(
            app.stats.summarize(StatsScope::AllTime, &today).total_completions,
            1,
            "undoing an accidental reset must not double-count stats"
        );

        // Genuine Reset + re-solve DOES count as a second completion
        app.docs[0].clear_all();
        for (i, &b) in sol.iter().enumerate() {
            if b && i != last_fill {
                app.docs[0].cells[i] = CellState::Filled;
            }
        }
        app.prefs.tail_action = StylusAction::FillBlack;
        app.on_pen_down(cx, cy, 0.7, false, true, &mut renderer);
        app.on_pen_up();
        assert!(app.docs[0].solved);
        assert_eq!(
            app.stats.summarize(StatsScope::AllTime, &today).total_completions,
            2,
            "deliberately resetting and re-solving should record a new completion"
        );

        // 2. Physical Top button on Folders cancels an open folder prompt without leaving Folders
        app.screen = Screen::Folders;
        app.folder_prompt = Some(FolderPrompt::Creating { text: "Test".into() });
        app.on_button_down(PhysicalButton::Top, 1300);
        app.on_button_up(PhysicalButton::Top, 1340);
        assert!(app.folder_prompt.is_none());
        assert_eq!(app.screen, Screen::Folders);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn non_parser_hardening_online_ids_and_folder_migrations() {
        use crate::history::PuzzleDoc;
        use crate::library::LibraryMeta;
        use crate::online::{
            entry_display_label, load_local_library, local_non_puzzle_id,
            remove_library_puzzle_file, CatalogEntry, DirectImport, OnlineSource,
        };
        use crate::puzzle::Puzzle;
        use crate::stats::StatsLedger;
        use std::collections::HashSet;

        // 1. .non parser: UTF-8 BOM, omitted width/height, trailing metadata, mixed 0 clues
        let bom_non = "\u{feff}title \"BOM Heart\"\nby \"Author\"\nrows\n0 3\n1 1\n3\ncolumns\n3\n1 1\n3\ncopyright \"2026\"\nlicense CC-BY\ngoal \"111101111\"\n";
        let p = Puzzle::parse_non("bom-test", 1, bom_non).expect("BOM .non should parse");
        assert_eq!(p.title, "BOM Heart");
        assert_eq!(p.width, 3);
        assert_eq!(p.height, 3);
        assert_eq!(p.row_clues[0], vec![3]);
        assert_eq!(p.solution.len(), 9);

        // Reject oversized dimensions (> MAX_NONOGRAM_DIM) and impossible clue spans
        let too_big = "width 101\nheight 5\nrows\n1\n1\n1\n1\n1\ncolumns\n1\n";
        assert!(Puzzle::parse_non("big", 1, too_big).is_err());
        let bad_span = "width 5\nheight 2\nrows\n3,3\n1\ncolumns\n1\n1\n1\n1\n1\n";
        assert!(Puzzle::parse_non("bad-span", 1, bad_span).is_err());

        // 2. Uppercase .NON direct URL canonical ID + Nonogram-DB case-insensitive matching
        assert_eq!(
            DirectImport::NonUrl("https://example.com/Puzzles/Dragon.NON".into()).canonical_id(),
            "nonurl-dragon"
        );
        assert_eq!(
            DirectImport::NonUrl(
                "https://raw.githubusercontent.com/Sprunth/Nonogram-DB/master/db/webpbn/123.NON"
                    .into()
            )
            .canonical_id(),
            "nonogramdb-webpbn-123"
        );

        // 3. Spoiler-free entry display label hides title
        let ce = CatalogEntry {
            source: OnlineSource::WebPbn,
            canonical_id: "webpbn-42".into(),
            display_id: "#42".into(),
            fetch_target: "42".into(),
            title: "Secret Unicorn".into(),
            author: "Jane".into(),
            width: 10,
            height: 15,
            quality: Some(4.0),
            difficulty: Some(3.0),
            extra_meta: String::new(),
        };
        assert_eq!(entry_display_label(&ce, false), "\"Secret Unicorn\"");
        let masked = entry_display_label(&ce, true);
        assert!(!masked.contains("Unicorn"));
        assert!(masked.contains("42"));

        // 4. Deterministic subfolder .non IDs, root-before-subfolder ordering, -- in stem, folder rename & collision-safe delete
        let tmp = std::env::temp_dir().join("sumi_test_non_ids_migrations");
        let _ = std::fs::remove_dir_all(&tmp);
        let lib = tmp.join("library");
        std::fs::create_dir_all(lib.join("Animals")).unwrap();
        std::fs::create_dir_all(lib.join("Favorites")).unwrap();
        std::fs::create_dir_all(tmp.join("sheets")).unwrap();

        let non_text = "title Cat\nwidth 3\nheight 3\nrows\n1\n3\n1\ncolumns\n1\n3\n1\n";
        std::fs::write(lib.join("cat.non"), non_text).unwrap();
        std::fs::write(lib.join("Animals").join("CAT.NON"), non_text).unwrap();
        std::fs::write(lib.join("Favorites").join("cat.non"), non_text).unwrap();
        std::fs::write(lib.join("Animals").join("my--bird.non"), non_text).unwrap();

        assert_eq!(local_non_puzzle_id("cat", None), "local-cat");
        assert_eq!(local_non_puzzle_id("cat", Some("Favorites")), "local-cat--Favorites");

        let loaded = load_local_library(&tmp, 1);
        assert_eq!(loaded.len(), 4);
        assert!(loaded.iter().any(|p| p.id == "local-cat" && p.disk_folder.is_none()));
        assert!(loaded.iter().any(|p| p.id == "local-CAT--Animals"));
        assert!(loaded.iter().any(|p| p.id == "local-cat--Favorites"));
        assert!(loaded.iter().any(|p| p.id == "local-my--bird--Animals"));

        // Deleting Animals/CAT.NON and Animals/my--bird.non leaves Favorites/cat.non with its exact same ID!
        remove_library_puzzle_file(&tmp, "local-CAT--Animals", Some("Animals"));
        remove_library_puzzle_file(&tmp, "local-my--bird--Animals", Some("Animals"));
        assert!(!lib.join("Animals").join("CAT.NON").exists());
        assert!(!lib.join("Animals").join("my--bird.non").exists());
        let after_del = load_local_library(&tmp, 1);
        assert_eq!(after_del.len(), 2);
        assert!(after_del.iter().any(|p| p.id == "local-cat--Favorites"));
        assert!(after_del.iter().any(|p| p.id == "local-cat"));

        // Seed sheet + meta + stats for local-cat--Favorites, then rename Favorites -> Pets
        let fav_p = after_del.iter().find(|p| p.id == "local-cat--Favorites").unwrap();
        let mut fav_doc = PuzzleDoc::new(&fav_p.id, 3, 3);
        fav_doc.elapsed_secs = 77;
        fav_doc.solved = true;
        fav_doc
            .save(&tmp.join("sheets").join(format!("{}.json", fav_p.id)))
            .unwrap();

        let mut meta = LibraryMeta::default();
        meta.create_folder("Favorites", &tmp);
        meta.mark_solved(&fav_p.id);
        meta.removed_builtin_ids.insert("builtin-01".into());
        let mut stats = StatsLedger::default();
        stats.record_solve(fav_p, &fav_doc, 1_700_000_000, "2026-12-20");

        let (renamed_name, rename_migs) = meta
            .rename_folder_with_migrations("Favorites", "Pets", &tmp)
            .expect("rename Favorites -> Pets should succeed");
        assert_eq!(renamed_name, "Pets");
        assert_eq!(
            rename_migs,
            vec![("local-cat--Favorites".to_string(), "local-cat--Pets".to_string())]
        );
        for (old_id, new_id) in &rename_migs {
            assert!(stats.migrate_puzzle_id(old_id, new_id));
        }
        assert!(meta.is_solved("local-cat--Pets"));
        assert!(!meta.is_solved("local-cat--Favorites"));
        assert!(tmp.join("sheets").join("local-cat--Pets.json").exists());
        assert!(!tmp.join("sheets").join("local-cat--Favorites.json").exists());
        assert!(stats.records.contains_key("local-cat--Pets"));

        // Deleting folder Pets must NOT overwrite root library/cat.non!
        let del_migs = meta.delete_folder_with_migrations("Pets", &tmp);
        assert_eq!(
            del_migs,
            vec![("local-cat--Pets".to_string(), "local-cat_Pets".to_string())]
        );
        for (old_id, new_id) in &del_migs {
            assert!(stats.migrate_puzzle_id(old_id, new_id));
        }
        assert!(lib.join("cat.non").exists(), "root cat.non must remain untouched");
        assert!(lib.join("cat_Pets.non").exists(), "moved file gets collision-safe name");
        assert!(tmp.join("sheets").join("local-cat_Pets.json").exists());
        assert!(meta.is_solved("local-cat_Pets"));
        assert!(stats.records.contains_key("local-cat_Pets"));

        // 5. clear_solved_history_and_orphans preserves removed_builtin_ids
        let _ = meta.clear_solved_history_and_orphans(&tmp, &HashSet::new());
        assert!(
            meta.removed_builtin_ids.contains("builtin-01"),
            "wiping stats/history must not resurrect deleted built-in puzzles"
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn stats_streaks_trial_undo_and_diagonal_strokes() {
        use crate::app::{PhysicalButton, SumiApp};
        use crate::history::PuzzleDoc;
        use crate::layout::{PuzzleLayout, ScreenSize};
        use crate::prefs::ButtonHoldAction;
        use crate::puzzle::CellState;
        use crate::render::Renderer;
        use crate::stats::{DailyStats, LocalDateTime, StatsLedger, StatsScope};

        let tmp = std::env::temp_dir().join("sumi_test_stats_streaks_strokes");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let mut app = SumiApp::new(tmp.clone());
        let mut renderer = Renderer::new();

        // 1. Future-dated stats entries never break current_streak; solved_avg_secs excludes unfinished active time
        let mut ledger = StatsLedger::default();
        let p0 = &app.puzzles[0];
        let mut d0 = PuzzleDoc::new(&p0.id, p0.width, p0.height);
        d0.elapsed_secs = 60;
        ledger.record_solve(p0, &d0, 1_700_000_000, "2026-12-19");
        let p1 = &app.puzzles[1];
        let mut d1 = PuzzleDoc::new(&p1.id, p1.width, p1.height);
        d1.elapsed_secs = 120;
        ledger.record_solve(p1, &d1, 1_700_001_000, "2026-12-20");
        ledger.daily.insert(
            "2027-01-15".into(),
            DailyStats {
                puzzles_solved: 3,
                active_secs: 300,
                squares_filled: 50,
            },
        );
        ledger.daily.entry("2026-12-20".into()).or_default().active_secs += 1000;
        let today = LocalDateTime::from_ymd_hms(2026, 12, 20, 12, 0, 0);
        let summary = ledger.summarize(StatsScope::AllTime, &today);
        assert_eq!(summary.current_streak, 2, "future-dated entries must not break today's streak");
        assert_eq!(summary.longest_streak, 2);
        assert_eq!(summary.solved_avg_secs, Some(90), "avg per solved excludes unfinished active time");

        // 2. Trial commit undo/redo adjusts trial_commits; clear_all resets solved_recorded even on empty cells
        let mut doc = PuzzleDoc::new("trial-undo", 5, 5);
        doc.start_trial();
        doc.cells[0] = CellState::TrialFilled;
        assert!(doc.commit_trial());
        assert_eq!(doc.trial_commits, 1);
        assert!(doc.undo());
        assert_eq!(doc.trial_commits, 0);
        assert!(doc.redo());
        assert_eq!(doc.trial_commits, 1);

        let mut empty_recorded = PuzzleDoc::new("empty-rec", 5, 5);
        empty_recorded.solved_recorded = true;
        assert!(empty_recorded.clear_all());
        assert!(!empty_recorded.solved_recorded);

        // 3. Scanline-clipped diagonal raw pencil stroke paints crisp ink along the diagonal
        app.open_puzzle(1);
        app.prefs.top_button_hold = ButtonHoldAction::RawPencilLock;
        app.on_button_down(PhysicalButton::Top, 100);
        app.tick(600);
        let _ = app.render_if_needed(&mut renderer);
        let lay = PuzzleLayout::compute_for(&app.puzzles[1], app.prefs.design_style, ScreenSize::PORTRAIT);
        let (x0, y0) = lay.cell_center(0, 0);
        let (x1, y1) = lay.cell_center(4, 4);
        app.on_pen_down(x0, y0, 0.7, false, false, &mut renderer);
        app.on_pen_move(x1, y1, 0.7, &mut renderer);
        app.on_pen_up();
        app.on_button_up(PhysicalButton::Top, 700);
        let _ = app.render_if_needed(&mut renderer);
        // Midpoint along diagonal should have dark ink drawn (not pure white paper 255,255,255)
        let mx = ((x0 + x1) * 0.5).round() as usize;
        let my = ((y0 + y1) * 0.5).round() as usize;
        let idx = (my * renderer.width as usize + mx) * 3;
        let r = renderer.pixels[idx];
        let g = renderer.pixels[idx + 1];
        let b = renderer.pixels[idx + 2];
        assert!(
            r < 220 || g < 220 || b < 220,
            "diagonal raw pencil stroke midpoint ({},{}) should have ink, got ({},{},{})",
            mx, my, r, g, b
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn non_parser_case_insensitive_tabs_and_invalid_goal_fallback() {
        let sample = "Title\t\"Cross\"\nBY\t\"Author\"\nWIDTH\t5\nHEIGHT\t5\nGoal\t\"0000000000000000000000000\"\nROWS\n1\n1\n5\n1\n1\nCOLUMNS\n1\n1\n5\n1\n1\n";
        let p = Puzzle::parse_non("cross", 1, sample).expect("valid case-insensitive .non");
        assert_eq!(p.title, "Cross");
        assert_eq!(p.author, "Author");
        assert_eq!(p.width, 5);
        assert_eq!(p.height, 5);
        assert!(p.solution[12], "corrupted goal should fall back to line-logic solution");
    }

    #[test]
    fn online_parsers_handle_unrated_stars_entities_dims_and_nonogramdb_urls() {
        use crate::online::{
            load_local_library, parse_find_catalog, parse_hanjiestar_puzzle_html,
            parse_nonogramdb_tree_json, parse_webpbn_xml,
        };

        // 1. WebPBN unrated quality (star0.png) keeps quality=None and assigns second star to difficulty
        let html = r#"
            <table><tr>
              <td><a href="play.cgi?id=12345">#12345: Bob&rsquo;s &amp;lt;Cat&amp;gt; &#8217;26 &#x27;ok&#x27; &mdash; test</a></td>
              <td>10x10</td>
              <td><img src="img/star0.png"><img src="img/star12.png"></td>
              <td><a href="read.cgi?12345">2</a></td>
              <td>Tester (10)</td>
            </tr></table>
        "#;
        let entries = parse_find_catalog(html);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].quality, None);
        assert_eq!(entries[0].difficulty, Some(3.0));
        assert_eq!(entries[0].title, "Bob's &lt;Cat&gt; ’26 'ok' — test");

        // 2. WebPBN XML and Hanjie-Star HTML reject oversized (> 100) puzzles
        let many_lines = "<line/>".repeat(101);
        let big_xml = format!(
            "<puzzleset><puzzle><title>Huge</title><clues type=\"columns\">{}</clues><clues type=\"rows\"><line/></clues></puzzle></puzzleset>",
            many_lines
        );
        assert!(parse_webpbn_xml(&big_xml, 1, 1, false).is_err());

        let big_hs_rows = ";".repeat(100);
        let big_hs = format!(
            "<div id=\"puzzle-play\" data-rows-hints=\"{}\" data-cols-hints=\"1\"></div>",
            big_hs_rows
        );
        assert!(parse_hanjiestar_puzzle_html(&big_hs, "0123456789abcdef01234567", 1, false).is_err());

        // 3. Nonogram-DB percent-encodes spaces and matches uppercase .NON
        let tree_json = r#"{"tree":[{"path":"puzzles/my folder/Blue Cat.NON","type":"blob"}]}"#;
        let db = parse_nonogramdb_tree_json(tree_json).expect("valid tree json");
        assert_eq!(db.len(), 1);
        assert!(db[0].fetch_target.ends_with("puzzles/my%20folder/Blue%20Cat.NON"));
        assert_eq!(db[0].title, "Blue Cat");

        // 4. Hidden dotfolders/dotfiles skipped while punctuation folder names stay intact
        let tmp = std::env::temp_dir().join("sumi_test_usb_folders");
        let _ = std::fs::remove_dir_all(&tmp);
        let lib_dir = tmp.join("library");
        let trash = lib_dir.join(".Trashes");
        let fav = lib_dir.join("01. Favorites!");
        std::fs::create_dir_all(&trash).unwrap();
        std::fs::create_dir_all(&fav).unwrap();
        let mini = "width 2\nheight 2\nrows\n2\n0\ncolumns\n1\n1\n";
        std::fs::write(lib_dir.join("._ghost.non"), mini).unwrap();
        std::fs::write(trash.join("deleted.non"), mini).unwrap();
        std::fs::write(fav.join("dot.non"), mini).unwrap();

        let mut meta = crate::library::LibraryMeta::default();
        meta.sync_disk_folders(&tmp);
        assert!(!meta.folders.iter().any(|f| f.contains("Trashes")));
        assert!(meta.folders.iter().any(|f| f == "01. Favorites!"));

        let loaded = load_local_library(&tmp, 10);
        assert_eq!(loaded.len(), 1);
        assert_eq!(meta.folder_of(&loaded[0]), Some("01. Favorites!"));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn stats_30d_excludes_future_migrate_merges_and_doc_load_syncs_id() {
        use crate::app::SumiApp;
        use crate::history::PuzzleDoc;
        use crate::prefs::SleepScreen;
        use crate::render::Renderer;
        use crate::stats::{DailyStats, LocalDateTime, StatsLedger, StatsScope};

        let tmp = std::env::temp_dir().join("sumi_test_stats_doc_sleep");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        // 1. Last30Days excludes future-dated records and daily buckets
        let mut ledger = StatsLedger::default();
        let p0 = starter_folio().remove(0);
        let mut d0 = PuzzleDoc::new(&p0.id, p0.width, p0.height);
        d0.elapsed_secs = 90;
        ledger.record_solve(&p0, &d0, 1_700_000_000, "2026-12-20");
        ledger.daily.insert(
            "2027-02-01".into(),
            DailyStats {
                puzzles_solved: 4,
                active_secs: 600,
                squares_filled: 40,
            },
        );
        let mut future_p = p0.clone();
        future_p.id = "future-1".into();
        ledger.record_solve(&future_p, &d0, 1_800_000_000, "2027-02-01");
        let today = LocalDateTime::from_ymd_hms(2026, 12, 20, 12, 0, 0);
        let s30 = ledger.summarize(StatsScope::Last30Days, &today);
        assert_eq!(s30.unique_solved, 1);
        assert_eq!(s30.total_active_secs, 90);

        // 2. migrate_puzzle_id merges stats when new_id already exists
        let mut p_old = p0.clone();
        p_old.id = "old-id".into();
        let mut d_fast = PuzzleDoc::new("old-id", p0.width, p0.height);
        d_fast.elapsed_secs = 40;
        d_fast.checks_used = 0;
        ledger.record_solve(&p_old, &d_fast, 1_700_000_500, "2026-12-20");
        let mut p_new = p0.clone();
        p_new.id = "new-id".into();
        let mut d_slow = PuzzleDoc::new("new-id", p0.width, p0.height);
        d_slow.elapsed_secs = 120;
        d_slow.checks_used = 1;
        ledger.record_solve(&p_new, &d_slow, 1_700_000_200, "2026-12-19");
        assert!(ledger.migrate_puzzle_id("old-id", "new-id"));
        let merged = ledger.records.get("new-id").unwrap();
        assert_eq!(merged.solve_count, 2);
        assert_eq!(merged.best_solve_secs, 40);
        assert!(merged.pure_solve);

        // 3. PuzzleDoc::load_or_new updates puzzle_id and bumps next_stroke_id past max loaded id
        let sheet_path = tmp.join("sheets").join("renamed.json");
        let mut stale = PuzzleDoc::new("stale-id", 5, 5);
        let pt = StrokePoint { x: 1.0, y: 1.0, pressure: 0.5 };
        stale.strokes.push(crate::stroke::Stroke {
            id: 42,
            base_width: 2.0,
            is_trial: false,
            points: vec![pt],
            bounds: crate::stroke::Bounds::from_point(pt),
        });
        stale.next_stroke_id = 3;
        stale.save_durable(&sheet_path).unwrap();
        let loaded = PuzzleDoc::load_or_new(&sheet_path, "renamed", 5, 5);
        assert_eq!(loaded.puzzle_id, "renamed");
        assert!(loaded.next_stroke_id > 42);

        // 4. CheckAnswerKey on puzzle without answer key does NOT increment checks_used
        let mut app = SumiApp::new(tmp.clone());
        let mut renderer = Renderer::new();
        app.open_puzzle(0);
        app.puzzles[0].solution.clear();
        app.handle_menu_action(0, crate::render::MenuAction::CheckAnswerKey);
        assert_eq!(app.docs[0].checks_used, 0);

        // 5. render_sleep_screen commits an active fill gesture into undo history
        app.open_puzzle(1);
        let lay = PuzzleLayout::compute_for(&app.puzzles[1], app.prefs.design_style, crate::layout::ScreenSize::PORTRAIT);
        let (cx, cy) = lay.cell_center(0, 0);
        app.prefs.sleep_screen = SleepScreen::PuzzlePoster;
        app.on_pen_down(cx, cy, 0.7, false, false, &mut renderer);
        app.render_sleep_screen(&mut renderer);
        assert!(!app.docs[1].undo_stack.is_empty());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn trial_fillblack_protects_permanent_smartpencil_commits_and_100x100_fits() {
        let prefs = Preferences {
            auto_x_line_enabled: true,
            auto_x_single_enabled: true,
            ..Default::default()
        };

        let puzzle = starter_folio().remove(0);
        let layout = PuzzleLayout::compute_for(
            &puzzle,
            DesignStyle::Instrument,
            crate::layout::ScreenSize::PORTRAIT,
        );

        // 1. Trial Mode FillBlack leaves permanent Filled cells untouched
        let mut doc = PuzzleDoc::new(&puzzle.id, puzzle.width, puzzle.height);
        let c00 = doc.cell_idx(0, 0);
        doc.cells[c00] = CellState::Filled;
        doc.start_trial();
        let (x0, y0) = layout.cell_center(0, 0);
        let (x1, y1) = layout.cell_center(0, 1);
        let (mut gest, _) = ActiveGesture::begin(
            ActiveTool::FillBlack,
            StrokePoint::new(x0, y0, 0.7),
            &mut doc,
            &layout,
            &prefs,
        );
        let _ = gest.extend(StrokePoint::new(x1, y1, 0.7), &mut doc, &layout, &prefs);
        let upd = gest.finish(&mut doc, &layout, &prefs);
        assert!(upd.committed_changes);
        assert_eq!(doc.cells[doc.cell_idx(0, 0)], CellState::Filled);
        assert_eq!(doc.cells[doc.cell_idx(0, 1)], CellState::TrialFilled);

        // 2. SmartPencil::finish sets committed_changes == true across all 4 cases
        // Case 4: raw freehand note
        let mut doc4 = PuzzleDoc::new(&puzzle.id, puzzle.width, puzzle.height);
        let (cx, cy) = layout.cell_center(1, 1);
        let (mut g4, _) = ActiveGesture::begin(
            ActiveTool::SmartPencil,
            StrokePoint::new(cx - 10.0, cy - 8.0, 0.5),
            &mut doc4,
            &layout,
            &prefs,
        );
        let _ = g4.extend(StrokePoint::new(cx + 8.0, cy - 4.0, 0.5), &mut doc4, &layout, &prefs);
        let u4 = g4.finish(&mut doc4, &layout, &prefs);
        assert!(u4.committed_changes, "raw stroke must set committed_changes");

        // Case 3: single-cell X (two intersecting diagonals)
        let mut doc3 = PuzzleDoc::new(&puzzle.id, puzzle.width, puzzle.height);
        let half = layout.cell_size as f32 * 0.32;
        let (mut g3a, _) = ActiveGesture::begin(
            ActiveTool::SmartPencil,
            StrokePoint::new(cx - half, cy - half, 0.6),
            &mut doc3,
            &layout,
            &prefs,
        );
        let _ = g3a.extend(StrokePoint::new(cx + half, cy + half, 0.6), &mut doc3, &layout, &prefs);
        assert!(g3a.finish(&mut doc3, &layout, &prefs).committed_changes);
        let (mut g3b, _) = ActiveGesture::begin(
            ActiveTool::SmartPencil,
            StrokePoint::new(cx + half, cy - half, 0.6),
            &mut doc3,
            &layout,
            &prefs,
        );
        let _ = g3b.extend(StrokePoint::new(cx - half, cy + half, 0.6), &mut doc3, &layout, &prefs);
        let u3 = g3b.finish(&mut doc3, &layout, &prefs);
        assert!(u3.committed_changes, "single-cell X must set committed_changes");
        assert_eq!(doc3.cells[doc3.cell_idx(1, 1)], CellState::Crossed);

        // Case 2: multi-cell straight X line
        let mut doc2 = PuzzleDoc::new(&puzzle.id, puzzle.width, puzzle.height);
        let (sx, sy) = layout.cell_center(2, 0);
        let (ex, ey) = layout.cell_center(2, 3);
        let (mut g2, _) = ActiveGesture::begin(
            ActiveTool::SmartPencil,
            StrokePoint::new(sx, sy, 0.6),
            &mut doc2,
            &layout,
            &prefs,
        );
        for i in 1..=8 {
            let t = i as f32 / 8.0;
            let _ = g2.extend(
                StrokePoint::new(sx + (ex - sx) * t, sy + (ey - sy) * t, 0.6),
                &mut doc2,
                &layout,
                &prefs,
            );
        }
        let u2 = g2.finish(&mut doc2, &layout, &prefs);
        assert!(u2.committed_changes, "multi-cell X line must set committed_changes");
        assert_eq!(doc2.cells[doc2.cell_idx(2, 1)], CellState::Crossed);

        // Case 1: straight out-and-back fill
        let scrub_prefs = Preferences {
            auto_fill_line_back: true,
            auto_fill_shaded: false,
            ..prefs.clone()
        };
        let mut doc1 = PuzzleDoc::new(&puzzle.id, puzzle.width, puzzle.height);
        let (fx, fy) = layout.cell_center(0, 2);
        let span = layout.cell_size as f32 * 0.36;
        let (mut g1, _) = ActiveGesture::begin(
            ActiveTool::SmartPencil,
            StrokePoint::new(fx - span, fy, 0.8),
            &mut doc1,
            &layout,
            &scrub_prefs,
        );
        let _ = g1.extend(StrokePoint::new(fx + span, fy, 0.85), &mut doc1, &layout, &scrub_prefs);
        let _ = g1.extend(StrokePoint::new(fx - span, fy, 0.85), &mut doc1, &layout, &scrub_prefs);
        let u1 = g1.finish(&mut doc1, &layout, &scrub_prefs);
        assert!(u1.committed_changes, "line out-and-back fill must set committed_changes");
        assert_eq!(doc1.cells[doc1.cell_idx(0, 2)], CellState::Filled);

        // 3. 100x100 worst-case checkerboard puzzle fits completely inside Portrait & Landscape
        let big = Puzzle {
            id: "big-100".into(),
            number: 100,
            title: "Giant Check".into(),
            author: String::new(),
            difficulty: 3,
            quality_rating: None,
            diff_rating: None,
            added_at: 0,
            disk_folder: None,
            built_in: false,
            source_url: None,
            width: 100,
            height: 100,
            row_clues: vec![vec![1; 50]; 100],
            col_clues: vec![vec![1; 50]; 100],
            solution: Vec::new(),
        };
        for screen in [
            crate::layout::ScreenSize::PORTRAIT,
            crate::layout::ScreenSize::LANDSCAPE,
        ] {
            let lay = PuzzleLayout::compute_for(&big, DesignStyle::Instrument, screen);
            assert!(lay.cell_size >= 6);
            assert!(lay.preview_rect.x0 >= 0, "left overflow on {:?}", screen);
            assert!(lay.preview_rect.y0 >= lay.header_h, "top overflow on {:?}", screen);
            assert!(
                lay.grid_rect.x1 <= screen.w as i32,
                "right overflow on {:?}: {} > {}",
                screen,
                lay.grid_rect.x1,
                screen.w
            );
            assert!(
                lay.grid_rect.y1 <= screen.h as i32 - lay.footer_h,
                "bottom overflow on {:?}: {} > {}",
                screen,
                lay.grid_rect.y1,
                screen.h as i32 - lay.footer_h
            );
        }
    }

    #[test]
    fn straight_out_and_back_strip_fills_row_and_column_and_preserves_manual_and_gridlines() {
        let p = &starter_folio()[1]; // 10x10
        let layout = PuzzleLayout::compute(p, DesignStyle::Instrument);
        let s = layout.cell_size as f32;

        // 1. Default (both toggles ON): dead-straight horizontal 4-cell out-and-back line fills all 4.
        let default_prefs = Preferences::default();
        assert!(default_prefs.auto_fill_line_back);
        assert!(default_prefs.auto_fill_shaded);
        let mut doc = PuzzleDoc::new(&p.id, p.width, p.height);
        let (x_start, y_mid) = layout.cell_center(2, 1);
        let (x_end, _) = layout.cell_center(2, 4);
        let (mut g, _) = ActiveGesture::begin(
            ActiveTool::SmartPencil,
            StrokePoint::new(x_start, y_mid, 0.6),
            &mut doc,
            &layout,
            &default_prefs,
        );
        for i in 1..=12 {
            let t = i as f32 / 12.0;
            g.extend(
                StrokePoint::new(x_start + (x_end - x_start) * t, y_mid, 0.6),
                &mut doc,
                &layout,
                &default_prefs,
            );
        }
        for i in 1..=12 {
            let t = i as f32 / 12.0;
            g.extend(
                StrokePoint::new(x_end + (x_start - x_end) * t, y_mid, 0.6),
                &mut doc,
                &layout,
                &default_prefs,
            );
        }
        g.finish(&mut doc, &layout, &default_prefs);
        for c in 1..=4 {
            assert_eq!(doc.cell(2, c), CellState::Filled, "col {} should fill on straight out-and-back", c);
        }
        assert_eq!(doc.strokes.len(), 0);
        // Undo-Snap restores raw graphite stroke cleanly.
        assert!(doc.undo());
        for c in 1..=4 {
            assert_eq!(doc.cell(2, c), CellState::Empty);
        }
        assert_eq!(doc.strokes.len(), 1);

        // 2. Vertical 3-cell straight out-and-back line fills all 3 cells.
        let (vx, vy_start) = layout.cell_center(3, 6);
        let (_, vy_end) = layout.cell_center(5, 6);
        let (mut gv, _) = ActiveGesture::begin(
            ActiveTool::SmartPencil,
            StrokePoint::new(vx, vy_start, 0.6),
            &mut doc,
            &layout,
            &default_prefs,
        );
        for i in 1..=9 {
            let t = i as f32 / 9.0;
            gv.extend(
                StrokePoint::new(vx, vy_start + (vy_end - vy_start) * t, 0.6),
                &mut doc,
                &layout,
                &default_prefs,
            );
        }
        for i in 1..=9 {
            let t = i as f32 / 9.0;
            gv.extend(
                StrokePoint::new(vx, vy_end + (vy_start - vy_end) * t, 0.6),
                &mut doc,
                &layout,
                &default_prefs,
            );
        }
        gv.finish(&mut doc, &layout, &default_prefs);
        for r in 3..=5 {
            assert_eq!(doc.cell(r, 6), CellState::Filled, "vertical row {} should fill on out-and-back", r);
        }

        // 3. Single-cell horizontal AND diagonal out-and-back fill when line_back is ON and shaded is OFF.
        let line_only = Preferences {
            auto_fill_line_back: true,
            auto_fill_shaded: false,
            ..Default::default()
        };
        let mut doc_line_only = PuzzleDoc::new(&p.id, p.width, p.height);
        let r11 = layout.cell_rect(1, 1);
        let (mut g1, _) = ActiveGesture::begin(
            ActiveTool::SmartPencil,
            StrokePoint::new(r11.x0 as f32 + 0.14 * s, r11.y0 as f32 + 0.5 * s, 0.6),
            &mut doc_line_only,
            &layout,
            &line_only,
        );
        g1.extend(
            StrokePoint::new(r11.x0 as f32 + 0.86 * s, r11.y0 as f32 + 0.5 * s, 0.6),
            &mut doc_line_only,
            &layout,
            &line_only,
        );
        g1.extend(
            StrokePoint::new(r11.x0 as f32 + 0.14 * s, r11.y0 as f32 + 0.5 * s, 0.6),
            &mut doc_line_only,
            &layout,
            &line_only,
        );
        g1.finish(&mut doc_line_only, &layout, &line_only);
        assert_eq!(doc_line_only.cell(1, 1), CellState::Filled, "1-cell horizontal line-back must fill");

        let r13 = layout.cell_rect(1, 3);
        let (mut gd, _) = ActiveGesture::begin(
            ActiveTool::SmartPencil,
            StrokePoint::new(r13.x0 as f32 + 0.18 * s, r13.y0 as f32 + 0.20 * s, 0.6),
            &mut doc_line_only,
            &layout,
            &line_only,
        );
        gd.extend(
            StrokePoint::new(r13.x0 as f32 + 0.82 * s, r13.y0 as f32 + 0.80 * s, 0.6),
            &mut doc_line_only,
            &layout,
            &line_only,
        );
        gd.extend(
            StrokePoint::new(r13.x0 as f32 + 0.20 * s, r13.y0 as f32 + 0.22 * s, 0.6),
            &mut doc_line_only,
            &layout,
            &line_only,
        );
        gd.finish(&mut doc_line_only, &layout, &line_only);
        assert_eq!(doc_line_only.cell(1, 3), CellState::Filled, "1-cell diagonal line-back must fill");

        // Broad multi-stroke manual shading MUST stay raw graphite when auto_fill_shaded is OFF!
        let mut line_only_thick = line_only.clone();
        line_only_thick.set_nib_boldness_mm(0.55);
        let r44 = layout.cell_rect(4, 4);
        for k in 0..8 {
            let v = 0.14 + (k as f32 / 7.0) * 0.72;
            let (mut gm, _) = ActiveGesture::begin(
                ActiveTool::SmartPencil,
                StrokePoint::new(r44.x0 as f32 + 0.12 * s, r44.y0 as f32 + v * s, 0.6),
                &mut doc_line_only,
                &layout,
                &line_only_thick,
            );
            gm.extend(
                StrokePoint::new(r44.x0 as f32 + 0.88 * s, r44.y0 as f32 + v * s, 0.6),
                &mut doc_line_only,
                &layout,
                &line_only_thick,
            );
            gm.finish(&mut doc_line_only, &layout, &line_only_thick);
        }
        assert_eq!(
            doc_line_only.cell(4, 4),
            CellState::Empty,
            "manual shading must NOT auto-fill when Color-In (% Shaded) is OFF"
        );
        assert_eq!(doc_line_only.strokes.len(), 8);

        // 4. Shaded ON, Line Out-and-Back OFF: thin out-and-back lines stay raw graphite, shading fills!
        let mut shaded_only = Preferences {
            auto_fill_line_back: false,
            auto_fill_shaded: true,
            ..Default::default()
        };
        shaded_only.set_fill_percent(50);
        shaded_only.set_nib_boldness_mm(0.25);
        let mut doc_shaded = PuzzleDoc::new(&p.id, p.width, p.height);
        let (mut gs4, _) = ActiveGesture::begin(
            ActiveTool::SmartPencil,
            StrokePoint::new(x_start, y_mid, 0.6),
            &mut doc_shaded,
            &layout,
            &shaded_only,
        );
        for i in 1..=10 {
            let t = i as f32 / 10.0;
            gs4.extend(
                StrokePoint::new(x_start + (x_end - x_start) * t, y_mid, 0.6),
                &mut doc_shaded,
                &layout,
                &shaded_only,
            );
        }
        for i in 1..=10 {
            let t = i as f32 / 10.0;
            gs4.extend(
                StrokePoint::new(x_end + (x_start - x_end) * t, y_mid, 0.6),
                &mut doc_shaded,
                &layout,
                &shaded_only,
            );
        }
        gs4.finish(&mut doc_shaded, &layout, &shaded_only);
        assert_eq!(doc_shaded.cell(2, 2), CellState::Empty, "line-back MUST stay raw when Line Out-and-Back is OFF");
        assert_eq!(doc_shaded.strokes.len(), 1);

        // Single-cell thin line-back also stays raw in shaded-only mode.
        let (mut gs1, _) = ActiveGesture::begin(
            ActiveTool::SmartPencil,
            StrokePoint::new(r11.x0 as f32 + 0.14 * s, r11.y0 as f32 + 0.5 * s, 0.6),
            &mut doc_shaded,
            &layout,
            &shaded_only,
        );
        gs1.extend(StrokePoint::new(r11.x0 as f32 + 0.86 * s, r11.y0 as f32 + 0.5 * s, 0.6), &mut doc_shaded, &layout, &shaded_only);
        gs1.extend(StrokePoint::new(r11.x0 as f32 + 0.14 * s, r11.y0 as f32 + 0.5 * s, 0.6), &mut doc_shaded, &layout, &shaded_only);
        gs1.finish(&mut doc_shaded, &layout, &shaded_only);
        assert_eq!(doc_shaded.cell(1, 1), CellState::Empty);

        // Manual coloring past 50% DOES fill in shaded-only mode!
        let r55 = layout.cell_rect(5, 5);
        let (mut gfill, _) = ActiveGesture::begin(
            ActiveTool::SmartPencil,
            StrokePoint::new(r55.x0 as f32 + 0.05 * s, r55.y0 as f32 + 0.05 * s, 0.6),
            &mut doc_shaded,
            &layout,
            &shaded_only,
        );
        for row in 0..18 {
            let v = 0.05 + (row as f32 / 17.0) * 0.90;
            let (u0, u1) = if row % 2 == 0 { (0.05, 0.95) } else { (0.95, 0.05) };
            gfill.extend(StrokePoint::new(r55.x0 as f32 + u0 * s, r55.y0 as f32 + v * s, 0.6), &mut doc_shaded, &layout, &shaded_only);
            gfill.extend(StrokePoint::new(r55.x0 as f32 + u1 * s, r55.y0 as f32 + v * s, 0.6), &mut doc_shaded, &layout, &shaded_only);
        }
        gfill.finish(&mut doc_shaded, &layout, &shaded_only);
        assert_eq!(doc_shaded.cell(5, 5), CellState::Filled, "coloring >50% must snap solid black in shaded-only mode");

        // 5. Straight out-and-back line drawn right on a grid border stays raw graphite!
        let mut doc_border = PuzzleDoc::new(&p.id, p.width, p.height);
        let border_y = (layout.grid_rect.y0 + 5 * layout.cell_size) as f32;
        let (mut gb, _) = ActiveGesture::begin(
            ActiveTool::SmartPencil,
            StrokePoint::new(x_start, border_y, 0.5),
            &mut doc_border,
            &layout,
            &default_prefs,
        );
        for i in 1..=8 {
            let t = i as f32 / 8.0;
            gb.extend(
                StrokePoint::new(x_start + (x_end - x_start) * t, border_y, 0.5),
                &mut doc_border,
                &layout,
                &default_prefs,
            );
        }
        for i in 1..=8 {
            let t = i as f32 / 8.0;
            gb.extend(
                StrokePoint::new(x_end + (x_start - x_end) * t, border_y, 0.5),
                &mut doc_border,
                &layout,
                &default_prefs,
            );
        }
        gb.finish(&mut doc_border, &layout, &default_prefs);
        assert_eq!(doc_border.strokes.len(), 1, "gridline out-and-back must stay raw graphite");
        assert_eq!(doc_border.cell(4, 2), CellState::Empty);
        assert_eq!(doc_border.cell(5, 2), CellState::Empty);

        // 6. Both OFF: line-back and shading stay raw; FillBlack tail marker still fills directly!
        let off_prefs = Preferences {
            auto_fill_line_back: false,
            auto_fill_shaded: false,
            ..Default::default()
        };
        let mut doc_off = PuzzleDoc::new(&p.id, p.width, p.height);
        let (mut goff, _) = ActiveGesture::begin(
            ActiveTool::SmartPencil,
            StrokePoint::new(x_start, y_mid, 0.6),
            &mut doc_off,
            &layout,
            &off_prefs,
        );
        goff.extend(StrokePoint::new(x_end, y_mid, 0.6), &mut doc_off, &layout, &off_prefs);
        goff.extend(StrokePoint::new(x_start, y_mid, 0.6), &mut doc_off, &layout, &off_prefs);
        goff.finish(&mut doc_off, &layout, &off_prefs);
        assert_eq!(doc_off.strokes.len(), 1, "both OFF must leave out-and-back stroke raw");
        assert_eq!(doc_off.cell(2, 2), CellState::Empty);

        let (gf, _) = ActiveGesture::begin(
            ActiveTool::FillBlack,
            StrokePoint::new(x_start, y_mid, 0.7),
            &mut doc_off,
            &layout,
            &off_prefs,
        );
        gf.finish(&mut doc_off, &layout, &off_prefs);
        assert_eq!(doc_off.cell(2, 1), CellState::Filled, "FillBlack tool must still fill directly");

        // 7. Legacy preferences.json migration preserves Off and defaults old enabled configs to both ON.
        let tmp = std::env::temp_dir().join("sumi_test_legacy_fill_prefs");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let p_off = tmp.join("off.json");
        std::fs::write(&p_off, r#"{"auto_fill_enabled":false,"fill_mode":"ClassicScrub"}"#).unwrap();
        let loaded_off = Preferences::load_or_default(&p_off);
        assert!(!loaded_off.auto_fill_line_back && !loaded_off.auto_fill_shaded);

        let p_on = tmp.join("on.json");
        std::fs::write(&p_on, r#"{"auto_fill_enabled":true,"fill_mode":"AreaPercent","fill_percent":65}"#).unwrap();
        let loaded_on = Preferences::load_or_default(&p_on);
        assert!(loaded_on.auto_fill_line_back && loaded_on.auto_fill_shaded);
        assert_eq!(loaded_on.fill_percent, 65);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn responsive_x_line_and_single_cell_x_handle_short_lines_hooks_and_curved_slashes() {
        let p = &starter_folio()[1]; // 10x10
        let layout = PuzzleLayout::compute(p, DesignStyle::Instrument);
        let prefs = Preferences::default();
        let s = layout.cell_size as f32;

        // 1. Short 2-cell center-to-center straight line (end_dist == 1.0) snaps both cells to X.
        let mut doc = PuzzleDoc::new(&p.id, p.width, p.height);
        let (x0, y0) = layout.cell_center(1, 2);
        let (x1, _) = layout.cell_center(1, 3);
        let (mut g_short, _) = ActiveGesture::begin(
            ActiveTool::SmartPencil,
            StrokePoint::new(x0, y0, 0.5),
            &mut doc,
            &layout,
            &prefs,
        );
        for i in 1..=6 {
            let t = i as f32 / 6.0;
            g_short.extend(StrokePoint::new(x0 + (x1 - x0) * t, y0, 0.5), &mut doc, &layout, &prefs);
        }
        g_short.finish(&mut doc, &layout, &prefs);
        assert_eq!(doc.cell(1, 2), CellState::Crossed);
        assert_eq!(doc.cell(1, 3), CellState::Crossed);

        // 2. Straight X line with a tiny 0.15-cell pen-lift hook snaps to X (not strip fill or raw).
        let (hx0, hy) = layout.cell_center(3, 1);
        let (hx1, _) = layout.cell_center(3, 4);
        let (mut g_hook, _) = ActiveGesture::begin(
            ActiveTool::SmartPencil,
            StrokePoint::new(hx0, hy, 0.5),
            &mut doc,
            &layout,
            &prefs,
        );
        for i in 1..=12 {
            let t = i as f32 / 12.0;
            g_hook.extend(StrokePoint::new(hx0 + (hx1 - hx0) * t, hy, 0.5), &mut doc, &layout, &prefs);
        }
        g_hook.extend(
            StrokePoint::new(hx1 - 0.15 * s, hy - 0.04 * s, 0.2),
            &mut doc,
            &layout,
            &prefs,
        );
        g_hook.finish(&mut doc, &layout, &prefs);
        for c in 1..=4 {
            assert_eq!(doc.cell(3, c), CellState::Crossed, "col {} should snap to X despite lift hook", c);
        }

        // 3. Single-cell X with curved polyline slashes + pen-lift hook snaps to Crossed.
        let r55 = layout.cell_rect(5, 5);
        let (mut s1, _) = ActiveGesture::begin(
            ActiveTool::SmartPencil,
            StrokePoint::new(r55.x0 as f32 + 0.18 * s, r55.y0 as f32 + 0.18 * s, 0.5),
            &mut doc,
            &layout,
            &prefs,
        );
        s1.extend(
            StrokePoint::new(r55.x0 as f32 + 0.42 * s, r55.y0 as f32 + 0.56 * s, 0.5),
            &mut doc,
            &layout,
            &prefs,
        );
        s1.extend(
            StrokePoint::new(r55.x0 as f32 + 0.80 * s, r55.y0 as f32 + 0.82 * s, 0.5),
            &mut doc,
            &layout,
            &prefs,
        );
        s1.extend(
            StrokePoint::new(r55.x0 as f32 + 0.72 * s, r55.y0 as f32 + 0.72 * s, 0.2),
            &mut doc,
            &layout,
            &prefs,
        );
        s1.finish(&mut doc, &layout, &prefs);

        let (mut s2, _) = ActiveGesture::begin(
            ActiveTool::SmartPencil,
            StrokePoint::new(r55.x0 as f32 + 0.82 * s, r55.y0 as f32 + 0.18 * s, 0.5),
            &mut doc,
            &layout,
            &prefs,
        );
        s2.extend(
            StrokePoint::new(r55.x0 as f32 + 0.54 * s, r55.y0 as f32 + 0.44 * s, 0.5),
            &mut doc,
            &layout,
            &prefs,
        );
        s2.extend(
            StrokePoint::new(r55.x0 as f32 + 0.20 * s, r55.y0 as f32 + 0.80 * s, 0.5),
            &mut doc,
            &layout,
            &prefs,
        );
        s2.finish(&mut doc, &layout, &prefs);
        assert_eq!(doc.cell(5, 5), CellState::Crossed, "curved hooked slashes must snap to X");

        // 4. Single-cell X with slight near-miss gap (0.08 cells) snaps to Crossed.
        let r62 = layout.cell_rect(6, 2);
        let (mut n1, _) = ActiveGesture::begin(
            ActiveTool::SmartPencil,
            StrokePoint::new(r62.x0 as f32 + 0.20 * s, r62.y0 as f32 + 0.20 * s, 0.5),
            &mut doc,
            &layout,
            &prefs,
        );
        n1.extend(
            StrokePoint::new(r62.x0 as f32 + 0.80 * s, r62.y0 as f32 + 0.80 * s, 0.5),
            &mut doc,
            &layout,
            &prefs,
        );
        n1.finish(&mut doc, &layout, &prefs);
        let (mut n2, _) = ActiveGesture::begin(
            ActiveTool::SmartPencil,
            StrokePoint::new(r62.x0 as f32 + 0.82 * s, r62.y0 as f32 + 0.18 * s, 0.5),
            &mut doc,
            &layout,
            &prefs,
        );
        n2.extend(
            StrokePoint::new(r62.x0 as f32 + 0.56 * s, r62.y0 as f32 + 0.44 * s, 0.5),
            &mut doc,
            &layout,
            &prefs,
        );
        n2.finish(&mut doc, &layout, &prefs);
        assert_eq!(doc.cell(6, 2), CellState::Crossed, "near-miss crossing slash should snap to X");

        // 5. Two parallel diagonal slashes in the same cell MUST stay raw graphite.
        let r77 = layout.cell_rect(7, 7);
        let strokes_before = doc.strokes.len();
        let (mut p1, _) = ActiveGesture::begin(
            ActiveTool::SmartPencil,
            StrokePoint::new(r77.x0 as f32 + 0.15 * s, r77.y0 as f32 + 0.25 * s, 0.5),
            &mut doc,
            &layout,
            &prefs,
        );
        p1.extend(
            StrokePoint::new(r77.x0 as f32 + 0.70 * s, r77.y0 as f32 + 0.80 * s, 0.5),
            &mut doc,
            &layout,
            &prefs,
        );
        p1.finish(&mut doc, &layout, &prefs);
        let (mut p2, _) = ActiveGesture::begin(
            ActiveTool::SmartPencil,
            StrokePoint::new(r77.x0 as f32 + 0.30 * s, r77.y0 as f32 + 0.18 * s, 0.5),
            &mut doc,
            &layout,
            &prefs,
        );
        p2.extend(
            StrokePoint::new(r77.x0 as f32 + 0.85 * s, r77.y0 as f32 + 0.73 * s, 0.5),
            &mut doc,
            &layout,
            &prefs,
        );
        p2.finish(&mut doc, &layout, &prefs);
        assert_eq!(doc.cell(7, 7), CellState::Empty, "parallel slashes must NOT snap to X");
        assert_eq!(doc.strokes.len(), strokes_before + 2);
    }

    #[test]
    fn factory_reset_solved_history_redownload_and_online_solved_filter() {
        use crate::app::{Screen, SumiApp};
        use crate::online::{redownload_import_for, DirectImport, SolvedFilter};
        use crate::prefs::ColorTheme;
        use crate::render::{Renderer, SettingsResetModal};
        use crate::render_stats::StatsClick;
        use crate::stats::{LocalDateTime, StatsScope};

        let tmp = std::env::temp_dir().join("sumi_test_factory_history_filter");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        // 1. Default Reset modal keeps wipe_history UNCHECKED by default.
        assert!(!SettingsResetModal::default().wipe_history);

        // 2. SolvedFilter cycles Any -> Unsolved -> SolvedOnly -> Any and filters accurately.
        let sf = SolvedFilter::Any;
        assert!(sf.matches(false) && sf.matches(true));
        let sf = sf.next();
        assert_eq!(sf, SolvedFilter::Unsolved);
        assert!(sf.matches(false) && !sf.matches(true));
        let sf = sf.next();
        assert_eq!(sf, SolvedFilter::SolvedOnly);
        assert!(!sf.matches(false) && sf.matches(true));
        assert_eq!(sf.next(), SolvedFilter::Any);

        // 3. redownload_import_for resolves WebPBN, Hanjie-Star URL & legacy hex ID, and .non URL.
        assert_eq!(
            redownload_import_for("webpbn-21011", None),
            Some(DirectImport::WebPbn(21011))
        );
        assert_eq!(
            redownload_import_for(
                "hanjiestar-5f101ddff4082d0001aae5c3",
                Some("https://www.hanjie-star.com/en-us/picross-puzzles/taureau/5f101ddff4082d0001aae5c3")
            ),
            Some(DirectImport::HanjieStar {
                id_hex: "5f101ddff4082d0001aae5c3".into(),
                url: "https://www.hanjie-star.com/en-us/picross-puzzles/taureau/5f101ddff4082d0001aae5c3".into(),
            })
        );
        assert_eq!(
            redownload_import_for("hanjiestar-5f101ddff4082d0001aae5c3", None),
            Some(DirectImport::HanjieStar {
                id_hex: "5f101ddff4082d0001aae5c3".into(),
                url: "https://www.hanjie-star.com/en-us/picross-puzzles/p/5f101ddff4082d0001aae5c3".into(),
            })
        );
        assert_eq!(
            redownload_import_for(
                "nonogramdb-gnonograms-42",
                Some("https://raw.githubusercontent.com/Sprunth/nonogram-db/master/db/gnonograms/42.non")
            ),
            Some(DirectImport::NonUrl(
                "https://raw.githubusercontent.com/Sprunth/nonogram-db/master/db/gnonograms/42.non".into()
            ))
        );
        assert_eq!(redownload_import_for("local-custom", None), None);

        // 4. Populate app state with a solved starter, a removed starter, a custom folder,
        //    a solved WebPBN record with source_url, and changed preferences.
        let mut app = SumiApp::new(tmp.clone());
        let mut renderer = Renderer::new();
        let today = LocalDateTime::from_ymd_hms(2026, 12, 20, 12, 0, 0);
        app.set_local_time(today);
        app.prefs.color_theme = ColorTheme::BlueprintIndigo;
        app.meta.create_folder("Travel", &tmp);
        let starter_id = app.puzzles[0].id.clone();
        let mut starter_doc = PuzzleDoc::new(&starter_id, 5, 5);
        starter_doc.elapsed_secs = 95;
        app.stats
            .record_solve(&app.puzzles[0], &starter_doc, 1_700_000_000, "2026-12-20");
        app.meta.mark_solved(&starter_id);
        app.meta.removed_builtin_ids.insert(starter_id.clone());

        let mut web_p = app.puzzles[1].clone();
        web_p.id = "webpbn-4242".into();
        web_p.title = "Saved Cat".into();
        web_p.built_in = false;
        web_p.source_url = Some("https://webpbn.com/play.cgi?id=4242".into());
        let mut web_doc = PuzzleDoc::new("webpbn-4242", web_p.width, web_p.height);
        web_doc.elapsed_secs = 210;
        app.stats
            .record_solve(&web_p, &web_doc, 1_700_000_500, "2026-12-20");
        app.meta.mark_solved("webpbn-4242");
        app.reload_all_puzzles();
        assert_eq!(app.puzzles.len(), 7);

        // Render Solved History tab -> must surface Open (present), Restore (deleted starter), Redownload (webpbn)!
        let hits = renderer.render_stats_page(
            &app.stats,
            StatsScope::History,
            &today,
            &app.puzzles,
            0,
            false,
            None,
        );
        assert!(hits.iter().any(|h| h.id == StatsClick::RestoreStarter(starter_id.clone())));
        assert!(hits.iter().any(|h| h.id == StatsClick::Redownload("webpbn-4242".into())));

        // 5. Factory Reset with wipe_history = FALSE restores all 8 starters, resets prefs & folders,
        //    AND preserves stats.records + meta.solved_ids!
        std::fs::write(tmp.join("library").join("extra.non"), "width 2\nheight 2\nrows\n2\n0\ncolumns\n1\n1\n").unwrap();
        app.factory_reset(false);
        assert_eq!(app.screen, Screen::Index);
        assert_eq!(app.prefs.color_theme, ColorTheme::SignalVermilion);
        assert_eq!(app.puzzles.len(), 8);
        assert!(!app.meta.folders.iter().any(|f| f == "Travel"));
        assert!(!tmp.join("library").join("extra.non").exists());
        assert!(app.stats.records.contains_key("webpbn-4242"));
        assert_eq!(
            app.stats.records.get("webpbn-4242").and_then(|r| r.source_url.as_deref()),
            Some("https://webpbn.com/play.cgi?id=4242")
        );
        assert!(app.meta.is_solved("webpbn-4242"));

        // 6. Factory Reset with wipe_history = TRUE wipes stats and solved_ids too!
        app.factory_reset(true);
        assert!(app.stats.records.is_empty());
        assert!(app.stats.daily.is_empty());
        assert!(app.meta.solved_ids.is_empty());
        assert_eq!(app.puzzles.len(), 8);

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
