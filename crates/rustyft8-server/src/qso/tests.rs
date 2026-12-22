// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use rustyft8::message::{pack77, unpack77, Context};

// ---- helpers -----------------------------------------------------------------------------

/// Slot start time for slot number `n` (even n = parity 0).
fn slot(n: i64) -> f64 {
    1_700_000_010.0 - (1_700_000_010.0 % 15.0) + 15.0 * n as f64 - 15.0 * ((1_700_000_010.0 / 15.0f64).floor() as i64 & 1) as f64
}

fn rx(text: &str, snr: i32, freq: f32, slot_no: i64) -> Rx {
    Rx { text: text.into(), snr, dt: 0.1, freq, slot_start: slot(slot_no) }
}

fn engine(call: &str, grid: &str) -> QsoEngine {
    QsoEngine::new(QsoConfig { my_call: call.into(), my_grid: grid.into(), ..QsoConfig::default() })
}

// ---- message generation ------------------------------------------------------------------

#[test]
fn standard_messages() {
    let m = gen_std_msgs("K1ABC", "FN42", "W9XYZ", -11, true, None);
    assert_eq!(m[0], "W9XYZ K1ABC FN42");
    assert_eq!(m[1], "W9XYZ K1ABC -11");
    assert_eq!(m[2], "W9XYZ K1ABC R-11");
    assert_eq!(m[3], "W9XYZ K1ABC RR73");
    assert_eq!(m[4], "W9XYZ K1ABC 73");
    assert_eq!(m[5], "CQ K1ABC FN42");
    let m = gen_std_msgs("K1ABC", "FN42", "W9XYZ", 5, false, Some("DX"));
    assert_eq!(m[1], "W9XYZ K1ABC +05");
    assert_eq!(m[3], "W9XYZ K1ABC RRR");
    assert_eq!(m[5], "CQ DX K1ABC FN42");
}

#[test]
fn every_generated_message_survives_packing() {
    // Standard and nonstandard combinations: each message must pack and unpack to itself,
    // which is how WSJT-X validates what it will transmit.
    for (me, his) in [
        ("K1ABC", "W9XYZ"),
        ("K1ABC", "PJ4/K1ABC"),
        ("PJ4/K1ABC", "W9XYZ"),
        ("K1ABC", "YW18FIFA"),
        ("W9XYZ/P", "G4ABC"),
    ] {
        let msgs = gen_std_msgs(me, "FN42", his, -7, true, None);
        for (i, m) in msgs.iter().enumerate() {
            if m.is_empty() {
                continue;
            }
            let mut ctx = Context::new();
            let p = pack77(m, &mut ctx);
            let u = unpack77(&p.bits, false, &mut ctx);
            assert_eq!(u.as_deref(), Some(m.as_str()), "Tx{} for {me} <-> {his}", i + 1);
        }
    }
}

#[test]
fn nonstandard_calls_use_hashed_forms() {
    let m = gen_std_msgs("PJ4/K1ABC", "FN42", "W9XYZ", -7, true, None);
    assert_eq!(m[0], "<W9XYZ> PJ4/K1ABC");
    assert_eq!(m[1], "W9XYZ <PJ4/K1ABC> -07");
    assert_eq!(m[3], "<W9XYZ> PJ4/K1ABC RR73");
    let m = gen_std_msgs("K1ABC", "FN42", "PJ4/XYZ", -7, true, None);
    assert_eq!(m[0], "<PJ4/XYZ> K1ABC FN42");
    assert_eq!(m[3], "PJ4/XYZ <K1ABC> RR73");
}

// ---- parsing -----------------------------------------------------------------------------

#[test]
fn parsing() {
    let p = parse("CQ DX N0YPR DM42").unwrap();
    assert!(p.cq && p.cq_mod.as_deref() == Some("DX") && p.from == "N0YPR" && p.tail == Tail::Grid("DM42".into()));
    let p = parse("CQ K1ABC FN42").unwrap();
    assert!(p.cq && p.cq_mod.is_none() && p.from == "K1ABC");
    let p = parse("<W9XYZ> K1ABC R-09").unwrap();
    assert_eq!((p.to.as_str(), p.from.as_str(), p.tail.clone()), ("W9XYZ", "K1ABC", Tail::RReport(-9)));
    assert_eq!(parse("W9XYZ K1ABC RR73").unwrap().tail, Tail::Rr73);
    assert_eq!(parse("W9XYZ K1ABC 73").unwrap().tail, Tail::Seventy3);
    assert_eq!(parse("W9XYZ K1ABC R FN42").unwrap().tail, Tail::R(Some("FN42".into())));
    assert_eq!(parse("W9XYZ K1ABC +07").unwrap().tail, Tail::Report(7));
    assert!(parse("K1ABC RR73; W9XYZ <KH1/KH7Z> -08").is_none());
    assert!(parse("TNX BOB 73 GL").is_none());
    assert_eq!(base_call("PJ4/K1ABC"), "K1ABC");
    assert_eq!(base_call("K1ABC/P"), "K1ABC");
    assert!(std_call_gui("K1ABC/R") && std_call_gui("W9XYZ") && !std_call_gui("PJ4/K1ABC"));
    let d = grid_distance_km("FN42", "JO22").unwrap();
    assert!((5000.0..6500.0).contains(&d), "FN42-JO22 = {d}");
}

// ---- response table ----------------------------------------------------------------------

/// Put the engine mid-QSO as the station that answered a CQ: send Tx1, then feed replies.
fn answered_cq() -> QsoEngine {
    let mut e = engine("K1ABC", "FN42");
    e.start_qso(&rx("CQ W9XYZ EN37", -10, 1200.0, 0));
    e
}

#[test]
fn clicking_a_cq_queues_tx1_in_the_opposite_slot_on_their_frequency() {
    let mut e = answered_cq();
    assert_eq!(e.dx_call(), "W9XYZ");
    assert_eq!(e.current_tx(), 1);
    assert!(e.tx_enabled());
    assert_eq!(e.tx_freq(), 1200.0);
    assert_eq!(e.tx_parity(), 1); // CQ was in a parity-0 slot
    assert_eq!(e.tx_for_slot(slot(0)).0, None, "wrong parity");
    let (plan, _) = e.tx_for_slot(slot(1));
    let plan = plan.unwrap();
    assert_eq!(plan.message, "W9XYZ K1ABC FN42");
    assert_eq!(plan.freq, 1200.0);
    assert_eq!(plan.tx_number, 1);
}

#[test]
fn caller_side_full_qso() {
    let mut e = answered_cq();
    assert_eq!(e.tx_for_slot(slot(1)).0.unwrap().message, "W9XYZ K1ABC FN42");
    // They send us a report -> we answer R-report.
    e.on_decodes(&[rx("K1ABC W9XYZ -08", -12, 1200.0, 2)]);
    assert_eq!(e.progress(), Progress::RogerReport);
    let plan = e.tx_for_slot(slot(3)).0.unwrap();
    assert_eq!(plan.message, "W9XYZ K1ABC R-12", "report sent is the SNR we measured");
    // They send RR73 -> we send 73, log, and stop.
    e.on_decodes(&[rx("K1ABC W9XYZ RR73", -12, 1200.0, 4)]);
    let (plan, ev) = e.tx_for_slot(slot(5));
    assert_eq!(plan.unwrap().message, "W9XYZ K1ABC 73");
    let rec = ev.iter().find_map(|x| if let QsoEvent::Logged(r) = x { Some(r.clone()) } else { None }).unwrap();
    assert_eq!(rec.call, "W9XYZ");
    assert_eq!(rec.grid.as_deref(), Some("EN37"), "grid came from their CQ");
    assert_eq!(rec.rpt_rcvd.as_deref(), Some("-08"));
    assert_eq!(rec.rpt_sent.as_deref(), Some("-12"));
    assert!(!e.tx_enabled());
    assert_eq!(e.tx_for_slot(slot(7)).0, None);
}

#[test]
fn cq_side_full_qso_with_auto_reply() {
    let mut e = engine("K1ABC", "FN42");
    e.call_cq(0);
    assert_eq!(e.tx_for_slot(slot(0)).0.unwrap().message, "CQ K1ABC FN42");
    // Two stations reply; the policy (First) takes the earlier one.
    let ev = e.on_decodes(&[
        rx("K1ABC N0YPR DM42", -15, 900.0, 1),
        rx("K1ABC W9XYZ EN37", -5, 2000.0, 1),
    ]);
    assert!(ev.contains(&QsoEvent::Started { call: "N0YPR".into() }));
    assert_eq!(e.dx_call(), "N0YPR");
    assert_eq!(e.tx_freq(), 1500.0, "replies to us do not move the TX frequency");
    assert_eq!(e.tx_for_slot(slot(2)).0.unwrap().message, "N0YPR K1ABC -15");
    e.on_decodes(&[rx("K1ABC N0YPR R-10", -14, 900.0, 3)]);
    assert_eq!(e.tx_for_slot(slot(4)).0.unwrap().message, "N0YPR K1ABC RR73");
    // Sending RR73 completes (and logs) the QSO; TX stops.
    assert!(!e.tx_enabled());
}

#[test]
fn cq_reply_policies() {
    for (sel, want) in [
        (Select::First, "AA1AA"),
        (Select::MaxSnr, "CC3CC"),
        (Select::MinSnr, "BB2BB"),
        (Select::MaxDistance, "BB2BB"), // JO22 (Europe) is the farthest from FN42
    ] {
        let mut e = QsoEngine::new(QsoConfig {
            my_call: "K1ABC".into(),
            my_grid: "FN42".into(),
            reply_to_my_cq: Some(sel),
            ..QsoConfig::default()
        });
        e.call_cq(0);
        e.on_decodes(&[
            rx("K1ABC AA1AA FN31", -10, 800.0, 1),
            rx("K1ABC BB2BB JO22", -20, 1000.0, 1),
            rx("K1ABC CC3CC FN30", 3, 1200.0, 1),
        ]);
        assert_eq!(e.dx_call(), want, "{sel:?}");
    }
}

#[test]
fn manual_cq_replies_wait_for_a_click() {
    let mut e = QsoEngine::new(QsoConfig {
        my_call: "K1ABC".into(),
        my_grid: "FN42".into(),
        reply_to_my_cq: None,
        ..QsoConfig::default()
    });
    e.call_cq(0);
    let reply = rx("K1ABC W9XYZ EN37", -10, 1200.0, 1);
    e.on_decodes(std::slice::from_ref(&reply));
    assert_eq!(e.dx_call(), "");
    e.start_qso(&reply);
    assert_eq!(e.dx_call(), "W9XYZ");
    assert_eq!(e.tx_for_slot(slot(2)).0.unwrap().message, "W9XYZ K1ABC -10");
}

#[test]
fn auto_answer_cqs_when_idle() {
    let mut e = QsoEngine::new(QsoConfig {
        my_call: "K1ABC".into(),
        my_grid: "FN42".into(),
        answer_cqs: Some(Select::MaxSnr),
        ..QsoConfig::default()
    });
    assert!(!e.tx_enabled());
    e.on_decodes(&[
        rx("CQ AA1AA FN31", -18, 800.0, 0),
        rx("CQ DX BB2BB JO22", -4, 1000.0, 0),
        rx("W9XYZ N0YPR -03", 5, 1500.0, 0), // not a CQ
    ]);
    assert_eq!(e.dx_call(), "BB2BB");
    assert!(e.tx_enabled());
    assert_eq!(e.tx_for_slot(slot(1)).0.unwrap().message, "BB2BB K1ABC FN42");
    // No answer after pounce_max_tx calls: give up.
    for n in 1..6 {
        assert!(e.tx_for_slot(slot(1 + 2 * n)).0.is_some());
    }
    let (plan, ev) = e.tx_for_slot(slot(13));
    assert!(plan.is_none());
    assert!(ev.contains(&QsoEvent::TxStopped(StopReason::NoReply)));
    assert_eq!(e.dx_call(), "");
}

#[test]
fn partner_answering_someone_else_stops_us() {
    let mut e = answered_cq();
    e.tx_for_slot(slot(1));
    // The CQer replies to a different station right on our frequency.
    let ev = e.on_decodes(&[rx("N0YPR W9XYZ -05", -8, 1210.0, 2)]);
    assert!(ev.contains(&QsoEvent::TxStopped(StopReason::PartnerBusy)));
    assert!(!e.tx_enabled());
}

#[test]
fn repeats_until_answered_then_gives_up() {
    let mut e = answered_cq();
    for n in 0..8 {
        assert!(e.tx_for_slot(slot(1 + 2 * n)).0.is_some(), "repeat {n}");
    }
    let (plan, ev) = e.tx_for_slot(slot(17));
    assert!(plan.is_none());
    assert!(ev.contains(&QsoEvent::TxStopped(StopReason::TooManyRepeats)));
}

#[test]
fn watchdog_stops_a_long_cq_run() {
    let mut e = engine("K1ABC", "FN42");
    e.call_cq(0);
    for n in 0..12 {
        assert!(e.tx_for_slot(slot(2 * n)).0.is_some());
    }
    let (plan, ev) = e.tx_for_slot(slot(24));
    assert!(plan.is_none());
    assert!(ev.contains(&QsoEvent::TxStopped(StopReason::Watchdog)));
}

#[test]
fn ignores_other_peoples_conversations_and_our_own_echo() {
    let mut e = answered_cq();
    e.on_decodes(&[
        rx("N0YPR AA1AA -03", -8, 1700.0, 2),
        rx("K1ABC W9XYZ -08", -12, 1200.0, 2), // ours (we are K1ABC)
    ]);
    // The second line is for us, so the QSO advances; the first was ignored.
    assert_eq!(e.dx_call(), "W9XYZ");
    assert_eq!(e.progress(), Progress::RogerReport);
    let mut e2 = engine("K1ABC", "FN42");
    e2.on_decodes(&[rx("K1ABC K1ABC FN42", -8, 1700.0, 2)]);
    assert_eq!(e2.dx_call(), "");
}

#[test]
fn rrr_style_closing() {
    let mut e = QsoEngine::new(QsoConfig {
        my_call: "K1ABC".into(),
        my_grid: "FN42".into(),
        send_rr73: false,
        ..QsoConfig::default()
    });
    e.call_cq(0);
    e.on_decodes(&[rx("K1ABC W9XYZ EN37", -10, 1200.0, 1)]);
    e.tx_for_slot(slot(2));
    e.on_decodes(&[rx("K1ABC W9XYZ R-09", -10, 1200.0, 3)]);
    let (plan, ev) = e.tx_for_slot(slot(4));
    assert_eq!(plan.unwrap().message, "W9XYZ K1ABC RRR");
    assert!(ev.iter().all(|x| !matches!(x, QsoEvent::Logged(_))), "RRR does not complete the QSO");
    assert!(e.tx_enabled());
    // Their 73 completes it.
    let ev = e.on_decodes(&[rx("K1ABC W9XYZ 73", -10, 1200.0, 5)]);
    assert!(ev.iter().any(|x| matches!(x, QsoEvent::Logged(_))));
}

#[test]
fn continue_cq_resumes_calling_after_a_qso() {
    let mut e = QsoEngine::new(QsoConfig {
        my_call: "K1ABC".into(),
        my_grid: "FN42".into(),
        continue_cq: true,
        ..QsoConfig::default()
    });
    e.call_cq(0);
    e.on_decodes(&[rx("K1ABC W9XYZ EN37", -10, 1200.0, 1)]);
    e.tx_for_slot(slot(2));
    e.on_decodes(&[rx("K1ABC W9XYZ R-09", -10, 1200.0, 3)]);
    let (_, ev) = e.tx_for_slot(slot(4)); // RR73, logs
    assert!(ev.iter().any(|x| matches!(x, QsoEvent::Logged(_))));
    assert!(e.tx_enabled() && e.calling_cq());
    assert_eq!(e.tx_for_slot(slot(6)).0.unwrap().message, "CQ K1ABC FN42");
}

// ---- two stations talking to each other --------------------------------------------------

#[test]
fn two_engines_complete_a_qso() {
    let mut stations = [
        QsoEngine::new(QsoConfig { my_call: "K1ABC".into(), my_grid: "FN42".into(), ..QsoConfig::default() }),
        QsoEngine::new(QsoConfig {
            my_call: "W9XYZ".into(),
            my_grid: "EN37".into(),
            answer_cqs: Some(Select::First),
            ..QsoConfig::default()
        }),
    ];
    stations[0].call_cq(0);
    let mut logs: Vec<(usize, QsoRecord)> = Vec::new();
    let mut said = Vec::new();
    for n in 0..12 {
        // Who transmits in this slot, and what.
        let mut on_air: Vec<(usize, String, f32)> = Vec::new();
        for (who, e) in stations.iter_mut().enumerate() {
            let (plan, ev) = e.tx_for_slot(slot(n));
            for x in ev {
                if let QsoEvent::Logged(r) = x {
                    logs.push((who, r));
                }
            }
            if let Some(p) = plan {
                said.push(p.message.clone());
                on_air.push((who, p.message, p.freq));
            }
        }
        // Each station hears the other's transmission, never its own.
        for (who, e) in stations.iter_mut().enumerate() {
            let batch: Vec<Rx> = on_air
                .iter()
                .filter(|(from, _, _)| *from != who)
                .map(|(_, m, f)| rx(m, -10, *f, n))
                .collect();
            for x in e.on_decodes(&batch) {
                if let QsoEvent::Logged(r) = x {
                    logs.push((who, r));
                }
            }
        }
    }
    assert_eq!(
        said,
        ["CQ K1ABC FN42", "K1ABC W9XYZ EN37", "W9XYZ K1ABC -10", "K1ABC W9XYZ R-10", "W9XYZ K1ABC RR73", "K1ABC W9XYZ 73"]
    );
    assert_eq!(logs.len(), 2, "both sides log exactly once: {logs:?}");
    let by = |who: usize| logs.iter().find(|(w, _)| *w == who).map(|(_, r)| r.clone()).unwrap();
    assert_eq!(by(0).call, "W9XYZ");
    assert_eq!(by(1).call, "K1ABC");
    assert_eq!(by(0).grid.as_deref(), Some("EN37"));
    assert_eq!(by(1).grid.as_deref(), Some("FN42"));
    assert!(stations.iter().all(|e| !e.tx_enabled()), "both stop transmitting after the QSO");
}

// ---- starting anywhere in the cycle ------------------------------------------------------

#[test]
fn start_at_any_point_then_auto_sequencing_takes_over() {
    // Enter at Tx3 ("R-report") mid-QSO, as if taking over by hand: the engine sends Tx3, and
    // the partner's RR73 then drives the rest of the cycle automatically.
    let mut e = engine("K1ABC", "FN42");
    let ev = e.start_at(3, "W9XYZ", 1, Some(-7));
    assert!(ev.contains(&QsoEvent::Started { call: "W9XYZ".into() }));
    assert_eq!((e.current_tx(), e.progress()), (3, Progress::RogerReport));
    assert!(e.tx_enabled());
    assert_eq!(e.tx_for_slot(slot(0)).0, None, "wrong parity");
    assert_eq!(e.tx_for_slot(slot(1)).0.unwrap().message, "W9XYZ K1ABC R-07");
    e.on_decodes(&[rx("K1ABC W9XYZ RR73", -9, 1200.0, 2)]);
    let (plan, logged) = e.tx_for_slot(slot(3));
    assert_eq!(plan.unwrap().message, "W9XYZ K1ABC 73");
    assert!(logged.iter().any(|x| matches!(x, QsoEvent::Logged(_))), "QSO completes and logs");
}

#[test]
fn start_at_each_tx_number_sends_that_message() {
    for (n, want, progress) in [
        (1u8, "W9XYZ K1ABC FN42", Progress::Replying),
        (2, "W9XYZ K1ABC -12", Progress::Report),
        (3, "W9XYZ K1ABC R-12", Progress::RogerReport),
        (4, "W9XYZ K1ABC RR73", Progress::Rogers),
        (5, "W9XYZ K1ABC 73", Progress::Signoff),
    ] {
        let mut e = engine("K1ABC", "FN42");
        e.start_at(n, "W9XYZ", 0, Some(-12));
        assert_eq!(e.progress(), progress, "Tx{n}");
        assert_eq!(e.tx_for_slot(slot(0)).0.unwrap().message, want, "Tx{n}");
    }
    // Tx6 is CQ, whatever DX call is passed.
    let mut e = engine("K1ABC", "FN42");
    e.start_at(6, "W9XYZ", 0, None);
    assert_eq!(e.tx_for_slot(slot(0)).0.unwrap().message, "CQ K1ABC FN42");
    assert_eq!(e.dx_call(), "");
}

#[test]
fn calling_cq_hands_over_to_auto_sequencing() {
    // The documented "just start calling CQ" path: one call, then everything is automatic.
    let mut e = engine("K1ABC", "FN42");
    e.call_cq(0);
    let mut sent = Vec::new();
    let replies = [
        (1i64, "K1ABC W9XYZ EN37"),
        (3, "K1ABC W9XYZ R-10"),
        (5, "K1ABC W9XYZ 73"),
    ];
    for n in 0..6i64 {
        if let (Some(p), _) = e.tx_for_slot(slot(n)) {
            sent.push(p.message);
        }
        if let Some((_, msg)) = replies.iter().find(|(k, _)| *k == n) {
            e.on_decodes(&[rx(msg, -10, 1500.0, n)]);
        }
    }
    assert_eq!(sent, ["CQ K1ABC FN42", "W9XYZ K1ABC -10", "W9XYZ K1ABC RR73"]);
}

#[test]
fn set_tx_number_switches_message_without_losing_the_qso() {
    let mut e = engine("K1ABC", "FN42");
    e.start_at(2, "W9XYZ", 0, Some(-5));
    e.set_tx_number(4); // operator decides to jump straight to RR73
    assert_eq!(e.dx_call(), "W9XYZ", "partner kept");
    assert_eq!(e.tx_for_slot(slot(0)).0.unwrap().message, "W9XYZ K1ABC RR73");
    // Without a partner, only CQ can be selected.
    let mut e2 = engine("K1ABC", "FN42");
    e2.set_tx_number(3);
    assert_eq!(e2.current_tx(), 6);
}

#[test]
fn start_at_can_be_armed_without_transmitting() {
    let mut e = engine("K1ABC", "FN42");
    e.start_at(1, "W9XYZ", 0, None);
    e.stop_tx();
    assert_eq!(e.tx_for_slot(slot(0)).0, None);
    assert_eq!(e.dx_call(), "W9XYZ", "state is kept, ready to resume");
}
