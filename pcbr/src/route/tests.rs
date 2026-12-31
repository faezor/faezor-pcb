use super::*;
use super::negotiate::{local_budget, local_summary, nearest_first, rrr_over, widen_steps};
use super::sched::{make_full_foot, next_result, pack_batches, patch_boxes, BatchFoot, Tally};
use super::search::SEARCH_USED;
use super::stamp::{apply_occ_cell, foot_cells};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};


    #[test]
    fn a_scheduler_s_wait_wakes_the_pool_when_searches_wait_and_none_runs() {
        let (tx, rx) = std::sync::mpsc::channel::<(usize, u8, Instant)>();
        let tally = Tally::default();
        let woke = std::cell::Cell::new(0);
        let every = Duration::from_millis(40);
        // one search launched, none begun, none running: after the wait the pool is woken (here the wake runs the search)
        let r = next_result(&rx, 1, &tally, every, &|| {
            woke.set(woke.get() + 1);
            tally.started.fetch_add(1, Ordering::SeqCst);
            tally.sent.fetch_add(1, Ordering::SeqCst);
            tx.send((0, 7, Instant::now())).unwrap();
        });
        assert_eq!((r, woke.get()), ((0, 7), 1));
        // a search that runs is waited for, however long it takes: no wake
        tally.started.fetch_add(1, Ordering::SeqCst);
        let tx2 = tx.clone();
        let h = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            tx2.send((1, 9, Instant::now())).unwrap();
        });
        let r = next_result(&rx, 2, &tally, every, &|| woke.set(woke.get() + 1));
        h.join().unwrap();
        tally.sent.fetch_add(1, Ordering::SeqCst);
        assert_eq!((r, woke.get()), ((1, 9), 1));
        // a result that is there is taken at once
        tx.send((2, 3, Instant::now())).unwrap();
        let t0 = Instant::now();
        assert_eq!(next_result(&rx, 3, &tally, Duration::from_secs(30), &|| woke.set(woke.get() + 1)), (2, 3));
        assert!(t0.elapsed() < Duration::from_secs(5) && woke.get() == 1);
    }

    #[test]
    fn patch_boxes_are_one_per_cluster_of_conflict_cells() {
        // two cells 3 apart (one cluster, margin 2: within 2 x margin), one far off; the boxes grown by the margin and
        // clipped at the grid's edge
        let b = patch_boxes(100, 50, &[(0, 10, 10), (1, 12, 11), (0, 80, 40)], 2);
        assert_eq!(b, vec![(8, 8, 14, 13), (78, 38, 82, 42)]);
        // cells 4 apart (2 x margin) in different buckets: their boxes overlap and merge; 6 apart they stay two
        let b = patch_boxes(100, 50, &[(0, 10, 10), (0, 14, 10)], 2);
        assert_eq!(b, vec![(8, 8, 16, 12)]);
        let b = patch_boxes(100, 50, &[(0, 10, 10), (0, 16, 10)], 2);
        assert_eq!(b, vec![(8, 8, 12, 12), (14, 8, 18, 12)]);
        let b = patch_boxes(100, 50, &[(0, 0, 0)], 3);
        assert_eq!(b, vec![(0, 0, 3, 3)]);
    }

    #[test]
    fn a_local_repair_s_neighbours_are_the_nets_nearest_to_where_the_open_net_collides() {
        // net 0 runs by the window's middle, net 1 by the cells where the open net's path collides, net 2 far from
        // both, net 3 has no cell at all
        let paths: Vec<(usize, Vec<(i32, i32)>)> = vec![(0, vec![(50, 50), (60, 50)]), (1, vec![(200, 10), (200, 30)]), (2, vec![(400, 400)]), (3, vec![])];
        let pick = |probe: &[(i32, i32)], max: usize| nearest_first(paths.iter().map(|(i, v)| (*i, v.iter().copied())), probe, max);
        assert_eq!(pick(&[(201, 20), (203, 22)], 1), vec![1], "the net at the collision, not the one at the window's middle");
        assert_eq!(pick(&[(55, 52)], 2), vec![0, 1]);
        assert_eq!(pick(&[(201, 20)], 9), vec![1, 0, 2], "a net without a cell is no neighbour");
    }

    #[test]
    fn stuck_pair_plans_take_their_nearest_neighbours_in_two_then_four_then_eight() {
        assert_eq!(widen_steps(0), Vec::<usize>::new(), "no other plan: no trial");
        assert_eq!(widen_steps(1), vec![1]);
        assert_eq!(widen_steps(3), vec![2, 3], "the last trial takes all there are");
        assert_eq!(widen_steps(5), vec![2, 4, 5]);
        assert_eq!(widen_steps(8), vec![2, 4, 8]);
        assert_eq!(widen_steps(23), vec![2, 4, 8], "never more than eight");
        // which ones join: the plans that run nearest to the cells where the stuck ones collide (nearest_first)
        let plans: Vec<(usize, Vec<(i32, i32)>)> = vec![(7, vec![(100, 10), (100, 90)]), (8, vec![(140, 10), (140, 90)]), (9, vec![(400, 10), (400, 90)])];
        let near = nearest_first(plans.iter().map(|(i, v)| (*i, v.iter().copied())), &[(120, 50), (121, 51)], 8);
        assert_eq!(near, vec![8, 7, 9]);
        assert_eq!(&near[..widen_steps(near.len())[0]], &[8, 7]);
    }

    #[test]
    fn a_local_repair_s_budget_covers_its_rounds_and_its_clean_up() {
        let (rounds, rrr) = local_budget(300.0, 300.0);
        assert!((rounds - 180.0).abs() < 1e-9 && (rrr - 120.0).abs() < 1e-9, "{rounds} {rrr}");
        assert!(rounds + rrr <= 300.0 + 1e-9, "the step's two parts fit its budget");
        assert_eq!(local_budget(300.0, 60.0).1, 60.0, "never more than the run's own rip-up budget");
    }

    #[test]
    fn a_local_repair_says_in_one_line_how_it_went() {
        let l = |t: f64, s: &str| (t, s.to_string());
        let lines = vec![l(1.2, "iter 1: 3 conflicts"), l(180.3, "time limit"), l(180.4, "negotiation end: conflicting [\"A\"], no path []"),
                         l(200.2, "legalize: 3 conflicting nets, 1 re-routed clean, 2 left unrouted (2 rounds)"),
                         l(290.1, "rip-up/reroute round 1: +0 (open 2 -> 2)")];
        assert_eq!(local_summary(&lines, 291.2), "rounds 180 s, ended by their time limit; legalize: 3 conflicting nets, 1 re-routed clean, \
                   2 left unrouted (2 rounds) at 200 s; rip-up/reroute round 1: +0 (open 2 -> 2) at 290 s; 291 s in all");
        assert_eq!(local_summary(&[l(12.2, "negotiation end: conflicting [], no path []")], 12.3), "rounds 12 s; 12 s in all");
        let cut = vec![l(5.1, "negotiation end: conflicting [], no path [\"A\"]"),
                       l(130.2, "rip-up/reroute: this step's short budget (120 s) ended in round 1 after 1 of 2 open nets, no try for [\"B\"]")];
        assert_eq!(local_summary(&cut, 130.4), "rounds 5 s; the rip-up's budget ended; 130 s in all");
    }

    #[test]
    fn big_search_buffers_wait_for_the_budget_and_one_always_runs() {
        // the budget is process-wide: this test is the only one that takes from it (the others' boards are tiny)
        let cap = SEARCH_CAP.swap(3 * SEARCH_BIG, Ordering::Relaxed);
        let (a, b) = (std::sync::Arc::new(std::sync::Mutex::new(Search::new())), std::sync::Arc::new(AtomicUsize::new(0)));
        a.lock().unwrap().ensure(2 * SEARCH_BIG);
        assert_eq!(*SEARCH_USED.0.lock().unwrap(), 2 * SEARCH_BIG);
        // a second buffer of 2 x BIG does not fit beside the first: its thread waits until the first is released
        let (a2, b2) = (a.clone(), b.clone());
        let t = std::thread::spawn(move || {
            let mut s = Search::new();
            s.ensure(2 * SEARCH_BIG);
            b2.store(1, Ordering::SeqCst);
            drop(a2);
        });
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert_eq!(b.load(Ordering::SeqCst), 0, "the second big buffer must wait");
        a.lock().unwrap().release_if_big(SEARCH_BIG);
        t.join().unwrap();
        assert_eq!(b.load(Ordering::SeqCst), 1);
        assert_eq!(*SEARCH_USED.0.lock().unwrap(), 0, "both given back");
        // bigger than the whole budget: runs alone instead of waiting for ever
        let mut s = Search::new();
        s.ensure(5 * SEARCH_BIG);
        assert_eq!(*SEARCH_USED.0.lock().unwrap(), 5 * SEARCH_BIG);
        // a buffer that grows gives its share back before it takes the new one
        s.ensure(6 * SEARCH_BIG);
        assert_eq!(*SEARCH_USED.0.lock().unwrap(), 6 * SEARCH_BIG);
        drop(s);
        assert_eq!(*SEARCH_USED.0.lock().unwrap(), 0);
        SEARCH_CAP.store(cap, Ordering::Relaxed);
    }

    #[test]
    fn the_rip_up_budget_counts_after_the_first_round_of_the_run_s_own_repair() {
        let s = std::time::Duration::from_secs;
        // the run's own repair: the first round is never cut, however long it took; a later one is, once the time is over
        assert!(!rrr_over(s(4000), s(300), 0, false));
        assert!(rrr_over(s(301), s(300), 1, false));
        assert!(!rrr_over(s(299), s(300), 1, false));
        // a step with a short budget on purpose (a trial at a stall, a refill round): cut in any round
        assert!(rrr_over(s(61), s(60), 0, true));
        assert!(!rrr_over(s(59), s(60), 0, true));
    }

    #[test]
    fn the_8_ary_heap_pops_as_the_binary_heap() {
        let (mut d, mut b) = (DHeap::default(), std::collections::BinaryHeap::new());
        let mut x: u64 = 0x9e3779b97f4a7c15;
        for round in 0..20 {
            for _ in 0..(1000 + round * 37) {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                let k = x % 5000; // repeats on purpose
                d.push(k);
                b.push(k);
            }
            for _ in 0..(700 + round * 11) {
                assert_eq!(d.pop(), b.pop());
            }
        }
        while let Some(v) = b.pop() {
            assert_eq!(d.pop(), Some(v));
        }
        assert_eq!(d.pop(), None);
    }

    #[test]
    fn pack_batches_uses_tight_patch_boxes_with_per_net_safety_margin() {
        let g = Grid { x0: 0.0, y0: 0.0, w: 400, h: 400, res: 0.025 };
        let f = Fields {
            nl: 2,
            fd: vec![crate::field::Fd { lab: 0, d1: 1000, d2: 1000 }; g.tn() * 2],
            hole: vec![1000; g.tn()],
            dmax: 1.0,
            smd: vec![1000; g.tn()],
            smd_gap: 0.1,
            keep_tr: vec![Vec::new(); 2],
            kept_cu: Vec::new(),
            kept_tracks: Vec::new(),
            ng: 0,
            kept: Vec::new(),
            kept_in: Vec::new(),
            pth: Vec::new(),
            names: Vec::new(),
        };
        let fast = FastGrid::build(&g, &f, 2, 10, 10, 15, 10, 0.2);
        let ctx = Ctx {
            g,
            geo: None,
            no_patch: Default::default(),
            f: &f,
            fast: FastRef::Owned(fast),
            nl: 2,
            layer_cost: vec![1.0, 1.0],
            classes: vec![Class { r: 0.14 }, Class { r: 0.25 }, Class { r: 1.0 }],
            k_via: 1,
            r_via: 25,
            r_hole: 10,
            via_hw: 0.15,
            via_over: 0.0,
            via_cost: 40.0,
            bend45: 4.0,
            bend90: 16.0,
            astar_w: 1.2,
            max_expand: 100_000,
            why: None,
            via_gap_steps: 10,
            own_via_c: 10.0,
            gs: 20,
            gw: g.w.div_ceil(20),
            ref_penalty: 0.0,
            vt: Vec::new(),
        };
        // Two signal patches (write_r = 8, read_r = 10 -> required gap = 8 + 10 + 6 = 24 cells = 0.60 mm).
        // Even though both nets' whole-board windows overlap, patches 35 cells apart pack into 1 batch.
        let wa = vec![(40, 40, 80, 80)];
        let wb_far = vec![(115, 40, 155, 80)]; // distance = 35 > 24
        let wb_close = vec![(95, 40, 135, 80)]; // distance = 15 <= 24
        let todo = vec![0usize, 1usize];

        let far_feet = vec![
            BatchFoot::Patch { wins: &wa, write_r: 8, read_r: 10 },
            BatchFoot::Patch { wins: &wb_far, write_r: 8, read_r: 10 },
        ];
        assert_eq!(pack_batches(&ctx, &todo, &far_feet, 8), vec![vec![0, 1]]);

        let close_feet = vec![
            BatchFoot::Patch { wins: &wa, write_r: 8, read_r: 10 },
            BatchFoot::Patch { wins: &wb_close, write_r: 8, read_r: 10 },
        ];
        assert_eq!(pack_batches(&ctx, &todo, &close_feet, 8), vec![vec![0], vec![1]]);

        // A wide power net (write_r = 40, read_r = 40) against a signal net (8, 10) needs gap = 56 > 35:
        // must split into 2 batches for safety.
        let power_feet = vec![
            BatchFoot::Patch { wins: &wa, write_r: 40, read_r: 40 },
            BatchFoot::Patch { wins: &wb_far, write_r: 8, read_r: 10 },
        ];
        assert_eq!(pack_batches(&ctx, &todo, &power_feet, 8), vec![vec![0], vec![1]]);

        // Deterministic packing with 3 patches where #0 and #1 conflict, #2 is disjoint from #0 and #1.
        let wc = vec![(220, 220, 260, 260)];
        let three_feet = vec![
            BatchFoot::Patch { wins: &wa, write_r: 8, read_r: 10 },
            BatchFoot::Patch { wins: &wb_close, write_r: 8, read_r: 10 },
            BatchFoot::Patch { wins: &wc, write_r: 8, read_r: 10 },
        ];
        assert_eq!(pack_batches(&ctx, &[0, 1, 2], &three_feet, 8), vec![vec![0, 2], vec![1]]);
    }

    #[test]
    fn fastgrid_patch_bbox_and_undo_match_full_build() {
        let g = Grid { x0: 0.0, y0: 0.0, w: 64, h: 64, res: 0.025 };
        let mut f = Fields {
            nl: 2,
            fd: vec![crate::field::Fd { lab: 0, d1: 2000, d2: 2000 }; g.tn() * 2],
            hole: vec![2000; g.tn()],
            dmax: 0.8,
            smd: vec![2000; g.tn()],
            smd_gap: 0.09,
            keep_tr: vec![Vec::new(); 2],
            kept_cu: Vec::new(),
            kept_tracks: Vec::new(),
            ng: 0,
            kept: Vec::new(),
            kept_in: Vec::new(),
            pth: Vec::new(),
            names: Vec::new(),
        };
        let mut fg = FastGrid::build(&g, &f, 2, 350, 300, 600, 300, 0.2);
        let orig_fl = fg.cell_flags.clone();
        let orig_c = fg.coarse_min_d1.clone();

        let seg = [([0.4, 0.4], [0.9, 0.7], 0.05, 2u16)];
        let fp = f.patch_add_segs(&g, 0, &seg, 0.8);
        let fgp = fg.patch_bbox(&g, &f, 2, fp.bbox);

        let fg_full = FastGrid::build(&g, &f, 2, 350, 300, 600, 300, 0.2);
        assert_eq!(fg.cell_flags, fg_full.cell_flags);
        assert_eq!(fg.coarse_min_d1, fg_full.coarse_min_d1);

        fg.undo_patch(fgp);
        f.undo_patch(fp);
        assert_eq!(fg.cell_flags, orig_fl);
        assert_eq!(fg.coarse_min_d1, orig_c);
    }

    #[test]
    fn ocean_shortcut_proves_cross_board_net_and_witness_invalidates_on_block() {
        let g = Grid { x0: 0.0, y0: 0.0, w: 128, h: 128, res: 0.025 };
        let f = Fields {
            nl: 2,
            fd: vec![crate::field::Fd { lab: 0, d1: 2000, d2: 2000 }; g.tn() * 2],
            hole: vec![2000; g.tn()],
            dmax: 0.8,
            smd: vec![2000; g.tn()],
            smd_gap: 0.09,
            keep_tr: vec![Vec::new(); 2],
            kept_cu: Vec::new(),
            kept_tracks: Vec::new(),
            ng: 0,
            kept: Vec::new(),
            kept_in: Vec::new(),
            pth: Vec::new(),
            names: Vec::new(),
        };
        // Island 0 at (12, 12) on layer 0, Island 1 at (110, 110) on layer 1, Island 2 at (12, 110) on layer 0
        let isl0 = vec![(0u8, (12 * g.w + 12) as u32)];
        let isl1 = vec![(1u8, (110 * g.w + 110) as u32)];
        let isl2 = vec![(0u8, (110 * g.w + 12) as u32)];
        let net = NetR {
            name: "SIG".into(),
            label: 1,
            w: 0.1,
            wn: 0.09,
            k_full: 0,
            k_neck: 0,
            r_full: 350,
            r_neck: 300,
            lmask: 0b11,
            neck_cost: 0.0,
            vk: 1,
            vr: 600,
            vhw: 0.15,
            vh: 300,
            trunk: Vec::new(),
            islands: vec![isl0, isl1, isl2],
            win: (0, 0, 127, 127),
            nwin: (0, 0, 127, 127),
            neck: Vec::new(),
            deep: Default::default(),
            guide: Vec::new(),
            gwin: (0, 0, 0, 0),
            priority: 1.0,
            length_cost: 1.0,
            pres_scale: 1.0,
            via_mult: 1.0,
            vpair: 0.0,
            vstraight: 0,
            src_dir: Vec::new(),
            edge: None,
            attract: Default::default(),
            attract_core: Default::default(),
            attract_v: Default::default(),
            via_plan: None,
            nogo: Default::default(),
            noref: None,
            via_goal: None,
            goal_h: None,
            start: None,
            route: None,
            conflicts: 0,
            conf_cells: Vec::new(),
            conf_streak: 0,
            grow: 0,
            skip_guide: false,
            fails: 0,
            failed: false,
        };
        let fg = FastGrid::build(&g, &f, 2, 350, 300, 600, 300, 0.2);
        let ctx = Ctx {
            g,
            geo: None,
            no_patch: Default::default(),
            f: &f,
            fast: FastRef::Owned(fg),
            nl: 2,
            layer_cost: vec![1.0, 1.0],
            classes: vec![Class { r: 0.14 }, Class { r: 0.25 }],
            k_via: 1,
            r_via: 600,
            r_hole: 300,
            via_hw: 0.15,
            via_over: 0.0,
            via_cost: 40.0,
            bend45: 4.0,
            bend90: 16.0,
            astar_w: 1.2,
            max_expand: 100_000,
            why: None,
            via_gap_steps: 10,
            own_via_c: 10.0,
            gs: 20,
            gw: g.w.div_ceil(20),
            ref_penalty: 0.0,
            vt: Vec::new(),
        };
        let key = ocean_key(&ctx, &net).expect("net must be ocean-eligible");
        let ocean = OceanMap::build(&ctx, key);
        assert_ne!(ocean.big_c3d, 0);
        let mut sc = OceanScratch::new();
        let (isl_w, whole_w) = ocean_prove_net(&ctx, &net, &ocean, &mut sc);
        assert!(isl_w.iter().all(|w| w.is_some()), "all 3 islands must get certified witnesses");
        let whole = whole_w.expect("3-island whole tree must get certified witness");
        assert!(witness_valid_strict(&ctx, &net, &whole));

        // Now stamp a foreign obstacle right on top of a midpoint cell of whole.paths[0] -> witness_valid must return false!
        let mid = whole.paths[0][whole.paths[0].len() / 2];
        let mut f2 = Fields {
            nl: f.nl,
            fd: f.fd.clone(),
            hole: f.hole.clone(),
            dmax: f.dmax,
            smd: f.smd.clone(),
            smd_gap: f.smd_gap,
            keep_tr: f.keep_tr.clone(),
            kept_cu: f.kept_cu.clone(),
            kept_tracks: f.kept_tracks.clone(),
            ng: f.ng,
            kept: f.kept.clone(),
            kept_in: f.kept_in.clone(),
            pth: f.pth.clone(),
            names: f.names.clone(),
        };
        let (mx, my) = (g.x0 + mid.x as f64 * g.res, g.y0 + mid.y as f64 * g.res);
        f2.patch_add_segs(&g, mid.l as usize, &[([mx - 0.1, my], [mx + 0.1, my], 0.05, 9u16)], 0.8);
        let fg2 = FastGrid::build(&g, &f2, 2, 350, 300, 600, 300, 0.2);
        let ctx2 = Ctx { f: &f2, fast: FastRef::Owned(fg2), ..ctx };
        assert!(!witness_valid(&ctx2, &net, &whole), "blocked witness must be invalidated");
    }

    #[test]
    fn ocean_shortcut_never_falsely_proves_walled_island_and_handles_via_reversal() {
        let g = Grid { x0: 0.0, y0: 0.0, w: 128, h: 128, res: 0.025 };
        let mut f = Fields {
            nl: 2,
            fd: vec![crate::field::Fd { lab: 0, d1: 2000, d2: 2000 }; g.tn() * 2],
            hole: vec![2000; g.tn()],
            dmax: 0.8,
            smd: vec![2000; g.tn()],
            smd_gap: 0.09,
            keep_tr: vec![Vec::new(); 2],
            kept_cu: Vec::new(),
            kept_tracks: Vec::new(),
            ng: 0,
            kept: Vec::new(),
            kept_in: Vec::new(),
            pth: Vec::new(),
            names: Vec::new(),
        };
        // Case 1 (via 180° reversal): island 0 at (60, 64) on layer 0, island 1 at (104, 64) on layer 1.
        // Vertical wall on layer 0 at x = 80 (from y=0 to y=3.2 mm), AND hole-blocker at x >= 44 (only x < 44 allows vias!).
        // So layer 0 must walk WEST from x=60 to x<44, drop a via to layer 1, and reverse 180° EAST to (104, 64)!
        f.patch_add_segs(&g, 0, &[([2.0, 0.0], [2.0, 3.2], 0.05, 9u16)], 0.8);
        for y in 0..g.h {
            for x in 44..g.w {
                f.hole[g.t(x, y)] = 0;
            }
        }
        let isl0 = vec![(0u8, (64 * g.w + 60) as u32)];
        let isl1 = vec![(1u8, (64 * g.w + 104) as u32)];
        let net = NetR {
            name: "REV".into(),
            label: 1,
            w: 0.1,
            wn: 0.09,
            k_full: 0,
            k_neck: 0,
            r_full: 350,
            r_neck: 300,
            lmask: 0b11,
            neck_cost: 0.0,
            vk: 1,
            vr: 600,
            vhw: 0.15,
            vh: 300,
            trunk: Vec::new(),
            islands: vec![isl0, isl1],
            win: (0, 0, 127, 127),
            nwin: (0, 0, 127, 127),
            neck: Vec::new(),
            deep: Default::default(),
            guide: Vec::new(),
            gwin: (0, 0, 0, 0),
            priority: 1.0,
            length_cost: 1.0,
            pres_scale: 1.0,
            via_mult: 1.0,
            vpair: 0.0,
            vstraight: 0,
            src_dir: Vec::new(),
            edge: None,
            attract: Default::default(),
            attract_core: Default::default(),
            attract_v: Default::default(),
            via_plan: None,
            nogo: Default::default(),
            noref: None,
            via_goal: None,
            goal_h: None,
            start: None,
            route: None,
            conflicts: 0,
            conf_cells: Vec::new(),
            conf_streak: 0,
            grow: 0,
            skip_guide: false,
            fails: 0,
            failed: false,
        };
        let fg = FastGrid::build(&g, &f, 2, 350, 300, 600, 300, 0.2);
        let ctx = Ctx {
            g,
            geo: None,
            no_patch: Default::default(),
            f: &f,
            fast: FastRef::Owned(fg),
            nl: 2,
            layer_cost: vec![1.0, 1.0],
            classes: vec![Class { r: 0.14 }, Class { r: 0.25 }],
            k_via: 1,
            r_via: 600,
            r_hole: 300,
            via_hw: 0.15,
            via_over: 0.0,
            via_cost: 40.0,
            bend45: 4.0,
            bend90: 16.0,
            astar_w: 1.2,
            max_expand: 100_000,
            why: None,
            via_gap_steps: 10,
            own_via_c: 10.0,
            gs: 20,
            gw: g.w.div_ceil(20),
            ref_penalty: 0.0,
            vt: Vec::new(),
        };
        let key = ocean_key(&ctx, &net).unwrap();
        let ocean = OceanMap::build(&ctx, key);
        let mut sc = OceanScratch::new();
        let (isl_w, _) = ocean_prove_net(&ctx, &net, &ocean, &mut sc);
        assert!(isl_w[0].is_some() && isl_w[1].is_some(), "via 180° reversal must produce certified witnesses in both directions");
        assert!(witness_valid_strict(&ctx, &net, isl_w[0].as_ref().unwrap()));
        assert!(witness_valid_strict(&ctx, &net, isl_w[1].as_ref().unwrap()));

        // Case 2 (negative soundness): seal island 0 inside a closed foreign box on layer 0 (with vias already blocked
        // at x >= 44) -> ocean_prove_net MUST NOT return a witness!
        let mut f_wall = Fields {
            nl: f.nl,
            fd: f.fd.clone(),
            hole: f.hole.clone(),
            dmax: f.dmax,
            smd: f.smd.clone(),
            smd_gap: f.smd_gap,
            keep_tr: f.keep_tr.clone(),
            kept_cu: f.kept_cu.clone(),
            kept_tracks: f.kept_tracks.clone(),
            ng: f.ng,
            kept: f.kept.clone(),
            kept_in: f.kept_in.clone(),
            pth: f.pth.clone(),
            names: f.names.clone(),
        };
        // Box around (1.50, 1.60) mm on layer 0: x in [1.20, 1.80], y in [1.30, 1.90]
        f_wall.patch_add_segs(
            &g,
            0,
            &[
                ([1.20, 1.30], [1.80, 1.30], 0.05, 9u16),
                ([1.20, 1.90], [1.80, 1.90], 0.05, 9u16),
                ([1.20, 1.30], [1.20, 1.90], 0.05, 9u16),
                ([1.80, 1.30], [1.80, 1.90], 0.05, 9u16),
            ],
            0.8,
        );
        let fg_wall = FastGrid::build(&g, &f_wall, 2, 350, 300, 600, 300, 0.2);
        let ctx_wall = Ctx { f: &f_wall, fast: FastRef::Owned(fg_wall), ..ctx };
        let ocean_wall = OceanMap::build(&ctx_wall, key);
        let (isl_w2, whole_w2) = ocean_prove_net(&ctx_wall, &net, &ocean_wall, &mut sc);
        assert!(isl_w2.iter().all(|w| w.is_none()) && whole_w2.is_none(), "walled-in island must NEVER be proven reachable");
    }

    fn make_test_env(w: usize, h: usize, nl: usize) -> (Grid, Fields) {
        let g = Grid { x0: 0.0, y0: 0.0, w, h, res: 0.025 };
        let f = Fields {
            nl,
            fd: vec![crate::field::Fd { lab: 0, d1: 2000, d2: 2000 }; g.tn() * nl],
            hole: vec![2000; g.tn()],
            dmax: 0.8,
            smd: vec![2000; g.tn()],
            smd_gap: 0.09,
            keep_tr: vec![Vec::new(); nl],
            kept_cu: Vec::new(),
            kept_tracks: Vec::new(),
            ng: 0,
            kept: Vec::new(),
            kept_in: Vec::new(),
            pth: Vec::new(),
            names: Vec::new(),
        };
        (g, f)
    }

    fn make_test_ctx<'a>(g: Grid, f: &'a Fields, nl: usize, classes: Vec<Class>) -> Ctx<'a> {
        let fg = FastGrid::build(&g, f, nl, 350, 300, 600, 300, 0.2);
        Ctx {
            g,
            geo: None,
            no_patch: Default::default(),
            f,
            fast: FastRef::Owned(fg),
            nl,
            layer_cost: vec![1.0; nl],
            classes,
            k_via: 1,
            r_via: 600,
            r_hole: 300,
            via_hw: 0.15,
            via_over: 0.0,
            via_cost: 40.0,
            bend45: 4.0,
            bend90: 16.0,
            astar_w: 1.2,
            max_expand: 100_000,
            why: None,
            via_gap_steps: 10,
            own_via_c: 10.0,
            gs: 20,
            gw: g.w.div_ceil(20),
            ref_penalty: 0.0,
            vt: Vec::new(),
        }
    }

    fn make_test_net(name: &str, w: f64, wn: f64, vpair: f64, g: Grid) -> NetR {
        NetR {
            name: name.into(),
            label: 1,
            w,
            wn,
            k_full: 0,
            k_neck: 0,
            r_full: 350,
            r_neck: 300,
            lmask: 0b111,
            neck_cost: 0.0,
            vk: 1,
            vr: 600,
            vhw: 0.15,
            vh: 300,
            trunk: Vec::new(),
            islands: Vec::new(),
            win: (0, 0, g.w as i32 - 1, g.h as i32 - 1),
            nwin: (0, 0, g.w as i32 - 1, g.h as i32 - 1),
            neck: Vec::new(),
            deep: Default::default(),
            guide: Vec::new(),
            gwin: (0, 0, 0, 0),
            priority: 1.0,
            length_cost: 1.0,
            pres_scale: 1.0,
            via_mult: 1.0,
            vpair,
            vstraight: 0,
            src_dir: Vec::new(),
            edge: None,
            attract: Default::default(),
            attract_core: Default::default(),
            attract_v: Default::default(),
            via_plan: None,
            nogo: Default::default(),
            noref: None,
            via_goal: None,
            goal_h: None,
            start: None,
            route: None,
            conflicts: 0,
            conf_cells: Vec::new(),
            conf_streak: 0,
            grow: 0,
            skip_guide: false,
            fails: 0,
            failed: false,
        }
    }

    fn state_eq(a: &State, b: &State) -> bool {
        a.occ.len() == b.occ.len()
            && a.occ.iter().zip(&b.occ).all(|(va, vb)| {
                va.len() == vb.len()
                    && va.iter().zip(vb).all(|(x, y)| x.load(Ordering::Relaxed) == y.load(Ordering::Relaxed))
            })
            && a.occ_c.iter().zip(&b.occ_c).all(|(va, vb)| {
                va.len() == vb.len()
                    && va.iter().zip(vb).all(|(x, y)| x.load(Ordering::Relaxed) == y.load(Ordering::Relaxed))
            })
    }

    #[test]
    fn stamp_fast_parallel_matches_reference_footprint_bit_for_bit() {
        let (g, f) = make_test_env(160, 160, 3);
        let classes = vec![Class { r: 0.14 }, Class { r: 0.25 }, Class { r: 0.528 }, Class { r: 0.998 }];
        let ncls = classes.len();
        let ctx = make_test_ctx(g, &f, 3, classes);

        // Build a rich route: horizontal, vertical, 45° diagonal, narrow neck, via hop, plus a lone 1-node path
        let mut p0: Vec<Node> = Vec::new();
        for x in 20..=55 {
            p0.push(Node { l: 0, x, y: 30, narrow: x < 30 });
        }
        for d in 1..=35 {
            p0.push(Node { l: 0, x: 55 + d, y: 30 + d, narrow: false });
        }
        p0.push(Node { l: 2, x: 90, y: 65, narrow: false }); // through via 0 -> 2
        for y in 66..=110 {
            p0.push(Node { l: 2, x: 90, y, narrow: y > 100 });
        }
        let p1 = vec![Node { l: 1, x: 40, y: 120, narrow: true }]; // lone dot
        let route = Route { paths: vec![p0, p1], wide: Vec::new(), rim_starts: 0, single: Vec::new() };

        for vpair in [0.0, 6.0] {
            let net = make_test_net("SIG", 0.20, 0.10, vpair, g);
            let st_fast = State::new(ncls, &g, 3);
            let st_ref = State::new(ncls, &g, 3);

            ctx.stamp(&st_fast, &net, &route, true);

            // Reference: deduplicated union via foot_cells
            let cw4 = (st_ref.cw << 2) as i32;
            let ch4 = (st_ref.ch << 2) as i32;
            for k in 0..ncls {
                let mut seen = std::collections::HashSet::<(usize, i32, i32)>::new();
                foot_cells(&ctx, &net, &route, k, &mut |l, x, y| {
                    if seen.insert((l, x, y)) {
                        let c = ctx.sl(l, x, y);
                        apply_occ_cell(&st_ref.occ[k], &st_ref.occ_c[k], st_ref.cw, cw4, ch4, 3, l, x, y, c, true);
                    }
                });
            }
            assert!(state_eq(&st_fast, &st_ref), "fast parallel stamp must match foot_cells union bit-for-bit (vpair={vpair})");

            // Unstamping must return every occ and occ_c cell to exact 0
            ctx.stamp(&st_fast, &net, &route, false);
            let st_zero = State::new(ncls, &g, 3);
            assert!(state_eq(&st_fast, &st_zero), "unstamp must restore exact zero state (vpair={vpair})");
        }
    }

    #[test]
    fn differential_patch_stamp_matches_full_4x_stamp_bit_for_bit() {
        let (g, f) = make_test_env(200, 200, 3);
        let classes = vec![Class { r: 0.14 }, Class { r: 0.25 }, Class { r: 0.48 }, Class { r: 0.85 }];
        let ncls = classes.len();
        let ctx = make_test_ctx(g, &f, 3, classes);
        let mut net = make_test_net("PATCH_NET", 0.14, 0.09, 0.0, g);

        // Two islands at opposite ends + a multi-bend route with vias, diagonal, and an overlapping junction
        let mut p0: Vec<Node> = Vec::new();
        for x in 15..=70 {
            p0.push(Node { l: 0, x, y: 40, narrow: false });
        }
        p0.push(Node { l: 1, x: 70, y: 40, narrow: false }); // via inside box 1!
        for d in 1..=25 {
            p0.push(Node { l: 1, x: 70 + d, y: 40 + d, narrow: false });
        }
        for x in 96..=150 {
            p0.push(Node { l: 1, x, y: 65, narrow: false });
        }
        p0.push(Node { l: 2, x: 150, y: 65, narrow: false }); // via inside box 2!
        for y in 66..=160 {
            p0.push(Node { l: 2, x: 150, y, narrow: false });
        }
        // Second branch overlapping junction at (95, 65) on layer 1
        let mut p1: Vec<Node> = Vec::new();
        for y in 65..=120 {
            p1.push(Node { l: 1, x: 95, y, narrow: false });
        }
        let old = Route { paths: vec![p0, p1], wide: Vec::new(), rim_starts: 0, single: Vec::new() };
        net.islands = vec![
            vec![(0u8, (40 * g.w + 15) as u32)],
            vec![(2u8, (160 * g.w + 150) as u32)],
            vec![(1u8, (120 * g.w + 95) as u32)],
        ];
        net.route = Some(old.clone());
        // Two disjoint conflict clusters (covering both vias and overlapping junction boundary)
        net.conf_cells = vec![(1, 70, 40), (1, 76, 46), (2, 150, 65)];
        let pp = patch_plan(&ctx, &net, 12, 80).expect("patch_plan must succeed");
        assert_eq!(pp.wins.len(), 2, "must have 2 disjoint patch boxes");

        // Construct a valid replacement route inside pp.wins (keep + detour segments & new vias inside wins)
        let mut new_r = pp.keep.clone();
        let w0 = pp.wins[0];
        let mut det0 = Vec::new();
        for x in (w0.0 + 1)..=(w0.2 - 1) {
            det0.push(Node { l: 0, x, y: (w0.1 + w0.3) / 2, narrow: false });
        }
        det0.push(Node { l: 1, x: w0.2 - 1, y: (w0.1 + w0.3) / 2, narrow: false });
        let w1 = pp.wins[1];
        let mut det1 = Vec::new();
        for y in (w1.1 + 1)..=(w1.3 - 1) {
            det1.push(Node { l: 1, x: (w1.0 + w1.2) / 2, y, narrow: false });
        }
        det1.push(Node { l: 2, x: (w1.0 + w1.2) / 2, y: w1.3 - 1, narrow: false });
        new_r.paths.push(det0);
        new_r.paths.push(det1);

        // Pre-stamp another background net so occ > 1 overlaps exist
        let bg_net = make_test_net("BG", 0.12, 0.09, 0.0, g);
        let bg_route = Route {
            paths: vec![(30..=140).map(|x| Node { l: 1, x, y: 65, narrow: false }).collect()],
            wide: Vec::new(),
            rim_starts: 0,
            single: Vec::new(),
        };

        // 1. Test old -> keep -> new_r
        let st_ref = State::new(ncls, &g, 3);
        let st_diff = State::new(ncls, &g, 3);
        for st in [&st_ref, &st_diff] {
            ctx.stamp(st, &bg_net, &bg_route, true);
            ctx.stamp(st, &net, &old, true);
        }

        // Step A: old -> keep
        ctx.stamp(&st_ref, &net, &old, false);
        ctx.stamp(&st_ref, &net, &pp.keep, true);
        let delta = ctx.stamp_patch_diff(&st_diff, &net, &old, &pp.keep, &pp.wins, true);
        assert!(state_eq(&st_ref, &st_diff), "old -> keep diff must match full 2x stamp bit-for-bit");

        // Step B (rollback branch): keep -> old via apply_patch_delta_rev
        let st_ref_rb = State::new(ncls, &g, 3);
        let st_diff_rb = State::new(ncls, &g, 3);
        for st in [&st_ref_rb, &st_diff_rb] {
            ctx.stamp(st, &bg_net, &bg_route, true);
            ctx.stamp(st, &net, &old, true);
        }
        ctx.stamp(&st_ref_rb, &net, &old, false);
        ctx.stamp(&st_ref_rb, &net, &pp.keep, true);
        ctx.stamp(&st_ref_rb, &net, &pp.keep, false);
        ctx.stamp(&st_ref_rb, &net, &old, true);
        let delta_rb = ctx.stamp_patch_diff(&st_diff_rb, &net, &old, &pp.keep, &pp.wins, true);
        ctx.apply_patch_delta_rev(&st_diff_rb, &delta_rb);
        assert!(state_eq(&st_ref_rb, &st_diff_rb), "rollback apply_patch_delta_rev must match full 4x stamp bit-for-bit");

        // Step C (commit branch): keep -> new_r
        ctx.stamp(&st_ref, &net, &pp.keep, false);
        ctx.stamp(&st_ref, &net, &new_r, true);
        let _ = delta;
        let _ = ctx.stamp_patch_diff(&st_diff, &net, &pp.keep, &new_r, &pp.wins, false);
        assert!(state_eq(&st_ref, &st_diff), "keep -> new diff must match full 4x stamp bit-for-bit");
    }

    #[test]
    fn pack_batches_clips_grown_guides_and_uses_exact_reach() {
        let (g, f) = make_test_env(400, 400, 2);
        let classes = vec![Class { r: 0.14 }, Class { r: 0.25 }, Class { r: 1.0 }];
        let ctx = make_test_ctx(g, &f, 2, classes);
        let gw = ctx.gw;
        let gh = g.h.div_ceil(ctx.gs as usize);
        let words = (gw * gh).div_ceil(64);
        let set_bit = |v: &mut Vec<u64>, gx: usize, gy: usize| {
            let i = gy * gw + gx;
            v[i >> 6] |= 1u64 << (i & 63);
        };

        // Net A: guided at gcell (2, 2), win clipped to gcells 0..=4 (fine 0..=99), grow = 12 (would overflow to gx=14 unclipped!)
        let mut na = make_test_net("A", 0.10, 0.09, 0.0, g);
        na.win = (0, 0, 99, 99);
        na.grow = 12;
        na.guide = vec![0u64; words];
        set_bit(&mut na.guide, 2, 2);

        // Net B: guided at gcell (6, 2), win = (120..=159, 0..=99), grow = 0.
        // Between A's clipped gcell x=4 (fine 80..99) and B's gcell x=6 (fine 120..139) is gcell 5 (20 fine cells >= gap 18):
        // Clipping to n.win + 1-sided reach lets A and B pack into 1 batch!
        let mut nb = make_test_net("B", 0.10, 0.09, 0.0, g);
        nb.win = (120, 0, 159, 99);
        nb.grow = 0;
        nb.guide = vec![0u64; words];
        set_bit(&mut nb.guide, 6, 2);

        let fa = make_full_foot(&ctx, &na, 6, 6);
        let fb = make_full_foot(&ctx, &nb, 6, 6);
        assert_eq!(pack_batches(&ctx, &[0, 1], &[fa, fb], 8), vec![vec![0, 1]], "clipped grown guide + 1-sided reach packs disjoint nets");

        // Adjacent gcell (5, 2) (0 gcells gap, distance 1 fine cell < 18) MUST split into 2 batches
        let mut nc = make_test_net("C", 0.10, 0.09, 0.0, g);
        nc.win = (100, 0, 139, 99);
        nc.guide = vec![0u64; words];
        set_bit(&mut nc.guide, 5, 2);
        let fa2 = make_full_foot(&ctx, &na, 6, 6);
        let fc = make_full_foot(&ctx, &nc, 6, 6);
        assert_eq!(pack_batches(&ctx, &[0, 1], &[fa2, fc], 8), vec![vec![0], vec![1]], "adjacent gcells must split");

        // Wide power net (write_r = 40, read_r = 40 -> gap = 52 -> d_g = 3 gcells) vs Net B at x=6 (distance 2 gcells) MUST split
        let fa_wide = make_full_foot(&ctx, &na, 40, 40);
        let fb_sig = make_full_foot(&ctx, &nb, 6, 6);
        assert_eq!(pack_batches(&ctx, &[0, 1], &[fa_wide, fb_sig], 8), vec![vec![0], vec![1]], "wide power reach must enforce multi-gcell gap");

        // Two unguided/stitch nets separated by 25 fine cells (> gap 18) pack via exact BatchFoot::Boxes even inside adjacent gcells
        let mut s0 = make_test_net("S0", 0.10, 0.09, 0.0, g);
        s0.win = (10, 10, 30, 30);
        let mut s1 = make_test_net("S1", 0.10, 0.09, 0.0, g);
        s1.win = (55, 10, 75, 30); // gap = 25 > 18 (would have overlapped under +/-1 gcell padding!)
        let fs0 = make_full_foot(&ctx, &s0, 6, 6);
        let fs1 = make_full_foot(&ctx, &s1, 6, 6);
        assert_eq!(pack_batches(&ctx, &[0, 1], &[fs0, fs1], 8), vec![vec![0, 1]], "unguided/stitch Boxes use exact fine-cell reach");
    }

    #[test]
    fn two_sided_pocket_prunes_start_or_target_pocket_with_tight_touched_bb() {
        let (g, mut f) = make_test_env(240, 240, 2);
        // Build a solid copper ring around (30, 30) on both layers (radius ~14 cells) so (30, 30) is trapped in a ~700-cell pocket
        // while (200, 200) sits in the huge ~114k-cell open ocean!
        for l in 0..2 {
            for y in 16..=44 {
                for x in 16..=44 {
                    if x == 16 || x == 44 || y == 16 || y == 44 {
                        let t = crate::field::tile_layer_idx(g.t(x, y), 2, l);
                        f.fd[t] = crate::field::Fd { lab: 99, d1: 0, d2: 0 };
                    }
                }
            }
        }
        let classes = vec![Class { r: 0.14 }, Class { r: 0.25 }];
        let ctx = make_test_ctx(g, &f, 2, classes);
        let st = State::new(2, &g, 2);
        let full = (0, 0, g.w as i32 - 1, g.h as i32 - 1);
        let hard = Costs { pres: 0.0, hard: true };
        let mut sc = Search::new();

        // Case 1: start inside pocket (bigger island = 2 cells so it is picked as `first`), target in open ocean
        let mut n_start_trapped = make_test_net("START_POCKET", 0.10, 0.09, 0.0, g);
        n_start_trapped.islands = vec![
            vec![(0u8, (30 * g.w + 30) as u32), (0u8, (30 * g.w + 31) as u32)],
            vec![(0u8, (200 * g.w + 200) as u32)],
        ];
        assert!(route_net(&ctx, &st, &n_start_trapped, &mut sc, &hard, full, false, None).is_none());
        assert!(sc.pocket_dead, "two-sided pocket BFS must prove start-side pocket unreachable");
        assert!(sc.expanded < 8_000, "start pocket must prune in tiny expansions, got {}", sc.expanded);
        assert!(sc.touched_bb.2 < 60 && sc.touched_bb.3 < 60, "touched_bb must stay localized to start pocket, got {:?}", sc.touched_bb);

        // Case 2: target inside pocket, start in open ocean (start island = 2 cells so ocean is `first`)
        let mut n_tgt_trapped = make_test_net("TGT_POCKET", 0.10, 0.09, 0.0, g);
        n_tgt_trapped.islands = vec![
            vec![(0u8, (200 * g.w + 200) as u32), (0u8, (200 * g.w + 201) as u32)],
            vec![(0u8, (30 * g.w + 30) as u32)],
        ];
        assert!(route_net(&ctx, &st, &n_tgt_trapped, &mut sc, &hard, full, false, None).is_none());
        assert!(sc.pocket_dead, "two-sided pocket BFS must prove target-side pocket unreachable");
        assert!(sc.expanded < 8_000, "target pocket must prune in tiny expansions, got {}", sc.expanded);
        assert!(sc.touched_bb.2 < 60 && sc.touched_bb.3 < 60, "touched_bb must stay localized to target pocket, got {:?}", sc.touched_bb);

        // Case 3: open a 1-cell doorway in the ring on layer 1 -> must NOT be pruned and MUST route cleanly via layer 1!
        let mut f_open = f;
        f_open.fd[crate::field::tile_layer_idx(g.t(44, 30), 2, 1)] = crate::field::Fd { lab: 0, d1: 2000, d2: 2000 };
        let ctx_open = make_test_ctx(g, &f_open, 2, vec![Class { r: 0.14 }, Class { r: 0.25 }]);
        assert!(route_net(&ctx_open, &st, &n_start_trapped, &mut sc, &hard, full, false, None).is_some(),
                "1-cell doorway on layer 1 must NOT be falsely pruned by two-sided pocket BFS");
        assert!(!sc.pocket_dead);
        assert!(route_net(&ctx_open, &st, &n_tgt_trapped, &mut sc, &hard, full, false, None).is_some(),
                "1-cell doorway on layer 1 (reverse orientation) must NOT be falsely pruned");
        assert!(!sc.pocket_dead);
    }

    #[test]
    fn nested_checkout_search_in_rayon_never_deadlocks() {
        // Regression for multi-candidate Rayon work-stealing self-deadlock: if a Rayon worker already holds
        // a checked-out search lease and invokes an inner par_iter() (e.g. WHY NEED inside route_net1_inner),
        // another task stolen onto the exact same worker must get a fallback lease without blocking on pool[tid].
        use rayon::prelude::*;
        let pool = search_pool();
        let n = (rayon::current_num_threads() * 4).max(8);
        let done: usize = (0..n).into_par_iter().map(|i| {
            let mut outer = checkout_search(pool);
            outer.expanded = i;
            let inner: usize = (0..n).into_par_iter().map(|j| {
                let mut nested = checkout_search(pool);
                nested.expanded = j;
                1usize
            }).sum();
            inner
        }).sum();
        assert_eq!(done, n * n);
    }

    #[test]
    fn dilate_gcells_matches_scalar_reference() {
        let (g, f) = make_test_env(600, 450, 2);
        let ctx = make_test_ctx(g, &f, 2, vec![Class { r: 0.14 }, Class { r: 0.25 }]);
        let gh = (ctx.g.h as i32 + ctx.gs - 1) / ctx.gs;
        let gw = ctx.gw as i32;
        let total = (gw * gh) as usize;
        let mut bits = vec![0u64; total.div_ceil(64)];
        for &(gx, gy) in &[(0, 0), (gw - 1, gh - 1), (1, gh - 2), (gw / 2, gh / 2), (63 % gw, 3 % gh)] {
            let idx = (gy * gw + gx) as usize;
            bits[idx >> 6] |= 1u64 << (idx & 63);
        }
        for d in [0, 1, 2, 4, 7] {
            let got = super::sched::dilate_gcells(&ctx, &bits, d);
            let mut want = vec![0u64; bits.len()];
            if d == 0 {
                want.copy_from_slice(&bits);
            } else {
                for (wi, &w0) in bits.iter().enumerate() {
                    let mut w = w0;
                    while w != 0 {
                        let gi = (wi << 6) + w.trailing_zeros() as usize;
                        w &= w - 1;
                        if gi >= total { break; }
                        let (gx, gy) = ((gi as i32) % gw, (gi as i32) / gw);
                        for yy in (gy - d).max(0)..=(gy + d).min(gh - 1) {
                            for xx in (gx - d).max(0)..=(gx + d).min(gw - 1) {
                                let idx = (yy * gw + xx) as usize;
                                want[idx >> 6] |= 1u64 << (idx & 63);
                            }
                        }
                    }
                }
            }
            assert_eq!(got, want, "dilate_gcells mismatch for d={d}");
        }
    }
