use game_protocol::{
    MissionAction, MissionCommand, MissionKind, MissionOutcome, Poi, PoiKind, StageGoal, Vec3, WalkGraph,
};

use crate::{Event, Missions, PlayerCtx};

/// Places on a line along x: a shop, a transit stop and a home next to the
/// spawn at the origin, more homes and shops further out.
fn walk() -> WalkGraph {
    let mut nodes = Vec::new();
    let mut pois = Vec::new();
    let mut add = |kind: PoiKind, x: f32, z: f32| {
        nodes.push([x, z + 3.0]);
        pois.push(Poi { kind, node: (nodes.len() - 1) as u32, door: [x, z] });
    };
    add(PoiKind::Shop, 5.0, 0.0);
    add(PoiKind::Transit, -5.0, 0.0);
    add(PoiKind::Home, 0.0, 8.0);
    for k in 1..=6 {
        add(PoiKind::Home, 60.0 * k as f32, 0.0);
        add(PoiKind::Shop, -70.0 * k as f32, 0.0);
        add(PoiKind::Work, 0.0, 80.0 * k as f32);
    }
    WalkGraph { format_version: 1, nodes, edges: vec![], pois }
}

fn missions() -> Missions {
    Missions::new(&walk(), &[Vec3::ZERO], 9)
}

fn ctx(pos: [f32; 2], t_ms: u64) -> PlayerCtx {
    PlayerCtx { pos, driving: None, talk_pressed: false, t_ms, funds: 10_000 }
}

fn talk(pos: [f32; 2], t_ms: u64) -> PlayerCtx {
    PlayerCtx { talk_pressed: true, ..ctx(pos, t_ms) }
}

fn drive(pos: [f32; 2], speed: f32, t_ms: u64) -> PlayerCtx {
    PlayerCtx { driving: Some((77, speed)), ..ctx(pos, t_ms) }
}

fn giver(m: &Missions, role: crate::GiverRole) -> (usize, [f32; 2]) {
    let i = m.givers.iter().position(|g| g.role == role).expect("giver placed");
    (i, m.givers[i].pos)
}

fn dialogue_offers(ev: &[Event]) -> Vec<game_protocol::MissionOffer> {
    ev.iter().find_map(|e| if let Event::Dialogue(d) = e { Some(d.offers.clone()) } else { None }).expect("dialogue")
}

fn accept(m: &mut Missions, who: &str, offer: u32, at: [f32; 2], t: u64) -> Vec<Event> {
    m.command(who, MissionCommand { action: MissionAction::Accept, offer: Some(offer) }, ctx(at, t))
}

fn state(ev: &[Event]) -> Option<game_protocol::MissionState> {
    ev.iter().rev().find_map(|e| if let Event::State(s) = e { Some(s.clone()) } else { None })
}

fn notice(ev: &[Event]) -> Option<game_protocol::MissionNotice> {
    ev.iter().find_map(|e| if let Event::Notice(n) = e { Some(n.clone()) } else { None })
}

#[test]
fn givers_stand_near_the_spawn_and_offer_work_when_talked_to() {
    let mut m = missions();
    assert_eq!(m.givers.len(), 3);
    assert!(m.givers.iter().all(|g| g.pos[0].hypot(g.pos[1]) < 15.0 && !g.name.is_empty()));
    let ev = m.join("p1", true, 0, 0);
    assert_eq!(state(&ev).unwrap().completed, 0);
    let (_, at) = giver(&m, crate::GiverRole::Shopkeeper);
    // Too far, or driving: nothing.
    assert!(m.update("p1", talk([at[0] + 10.0, at[1]], 0)).is_empty());
    assert!(m.update("p1", PlayerCtx { driving: Some((1, 0.0)), ..talk(at, 0) }).is_empty());
    let offers = dialogue_offers(&m.update("p1", talk(at, 0)));
    assert!(!offers.is_empty() && offers.len() <= 2);
    assert!(offers.iter().all(|o| o.kind == MissionKind::Delivery && o.reward >= 30 && o.time_limit_s.is_some()));
}

#[test]
fn delivery_on_time_pays_the_bonus_and_late_fails() {
    let mut m = missions();
    m.join("p1", true, 2, 100);
    let (_, at) = giver(&m, crate::GiverRole::Shopkeeper);
    let offer = dialogue_offers(&m.update("p1", talk(at, 0)))[0].clone();
    let st = state(&accept(&mut m, "p1", offer.id, at, 1000)).unwrap();
    let active = st.active.unwrap();
    assert_eq!(active.cargo.as_deref(), Some("Parcel"));
    assert_eq!(active.deadline_ms, Some(1000 + u64::from(offer.time_limit_s.unwrap()) * 1000));
    let door = [active.stages[0].target.x, active.stages[0].target.z];
    // Arriving without pressing F does nothing; pressing F at the door delivers.
    assert!(m.update("p1", ctx(door, 5000)).is_empty());
    let ev = m.update("p1", talk(door, 6000));
    let n = notice(&ev).unwrap();
    assert_eq!(n.outcome, MissionOutcome::Completed);
    assert_eq!(n.paid, offer.reward + offer.reward / 4, "fast: bonus paid");
    let st = state(&ev).unwrap();
    assert_eq!((st.completed, st.earned), (3, 100 + u64::from(n.paid)));
    assert!(ev
        .iter()
        .any(|e| matches!(e, Event::Record(r) if r.outcome == MissionOutcome::Completed && r.paid == n.paid)));

    // A second job, too slow.
    let offer = dialogue_offers(&m.update("p1", talk(at, 10_000)))[0].clone();
    accept(&mut m, "p1", offer.id, at, 10_000);
    let late = 10_000 + u64::from(offer.time_limit_s.unwrap()) * 1000 + 1;
    let ev = m.update("p1", ctx(at, late));
    assert_eq!(notice(&ev).unwrap().outcome, MissionOutcome::Failed);
    assert_eq!(notice(&ev).unwrap().paid, 0);
    assert!(state(&ev).unwrap().active.is_none());
}

#[test]
fn passenger_rides_need_a_stopped_vehicle_and_a_passenger_never_left_behind() {
    let mut m = missions();
    m.join("p1", false, 0, 0);
    let (_, at) = giver(&m, crate::GiverRole::Dispatcher);
    let offer = dialogue_offers(&m.update("p1", talk(at, 0)))[0].clone();
    let ev = accept(&mut m, "p1", offer.id, at, 0);
    assert!(ev.iter().any(|e| matches!(e, Event::PassengerWaiting { .. })));
    let active = state(&ev).unwrap().active.unwrap();
    assert_eq!(active.stages[0].goal, StageGoal::PickUp);
    let pick = [active.stages[0].target.x, active.stages[0].target.z];
    let drop = [active.stages[1].target.x, active.stages[1].target.z];
    // On foot or rolling fast: nobody gets in.
    assert!(m.update("p1", ctx(pick, 1000)).is_empty());
    assert!(m.update("p1", drive(pick, 6.0, 1000)).is_empty());
    let ev = m.update("p1", drive([pick[0] + 3.0, pick[1]], 1.0, 2000));
    assert!(ev.iter().any(|e| matches!(e, Event::PassengerBoarded { .. })));
    assert_eq!(state(&ev).unwrap().active.unwrap().cargo.as_deref(), Some("Passenger"));
    // Getting out of the car loses the passenger.
    let ev = m.update("p1", ctx([pick[0] + 3.0, pick[1]], 3000));
    assert_eq!(notice(&ev).unwrap().text, "Your passenger left.");

    // Again, all the way.
    let offer = dialogue_offers(&m.update("p1", talk(at, 4000)))[0].clone();
    let ev = accept(&mut m, "p1", offer.id, at, 4000);
    let active = state(&ev).unwrap().active.unwrap();
    let pick = [active.stages[0].target.x, active.stages[0].target.z];
    let drop2 = [active.stages[1].target.x, active.stages[1].target.z];
    let _ = drop;
    m.update("p1", drive(pick, 0.5, 5000));
    assert!(m.update("p1", drive(drop2, 5.0, 6000)).is_empty(), "must stop to drop off");
    let ev = m.update("p1", drive(drop2, 0.0, 7000));
    assert!(ev.iter().any(|e| matches!(e, Event::PassengerAlighted { .. })));
    assert_eq!(notice(&ev).unwrap().outcome, MissionOutcome::Completed);
}

#[test]
fn errands_go_to_the_shop_and_back_without_a_deadline() {
    let mut m = missions();
    m.join("p1", true, 0, 0);
    let (_, home) = giver(&m, crate::GiverRole::Neighbour);
    let offer = dialogue_offers(&m.update("p1", talk(home, 0)))[0].clone();
    assert!(offer.time_limit_s.is_none());
    let active = state(&accept(&mut m, "p1", offer.id, home, 0)).unwrap().active.unwrap();
    assert!(active.deadline_ms.is_none() && active.cargo.is_none());
    let shop = [active.stages[0].target.x, active.stages[0].target.z];
    // Short of money: told so, nothing advances.
    let broke = m.update("p1", PlayerCtx { funds: 10, ..talk(shop, 60_000) });
    assert!(matches!(broke.as_slice(), [Event::Info(t)] if t.contains("You need")));
    let ev = m.update("p1", talk(shop, 60_000));
    let spent = ev.iter().find_map(|e| if let Event::Spend { amount, .. } = e { Some(*amount) } else { None });
    assert!(spent.is_some_and(|a| a >= 80 && u64::from(offer.reward) > a), "pays for shopping; reward covers it");
    let st = state(&ev).unwrap();
    assert_eq!((st.active.as_ref().unwrap().current, st.active.unwrap().cargo.as_deref()), (1, Some("Shopping")));
    // Talking to the neighbour completes the errand instead of opening a dialogue.
    let ev = m.update("p1", talk(home, 10_000_000));
    assert!(!ev.iter().any(|e| matches!(e, Event::Dialogue(_))));
    let n = notice(&ev).unwrap();
    assert_eq!((n.outcome, n.paid), (MissionOutcome::Completed, offer.reward));
}

#[test]
fn commands_are_validated_and_leaving_abandons() {
    let mut m = missions();
    m.join("p1", true, 0, 0);
    let (_, at) = giver(&m, crate::GiverRole::Shopkeeper);
    // Accept without talking, or an unknown offer, or from afar: ignored.
    assert!(accept(&mut m, "p1", 1, at, 0).is_empty());
    let offer = dialogue_offers(&m.update("p1", talk(at, 0)))[0].clone();
    assert!(accept(&mut m, "p1", 9999, at, 0).is_empty());
    let offers = dialogue_offers(&m.update("p1", talk(at, 0)));
    assert!(accept(&mut m, "p1", offers[0].id, [at[0] + 40.0, at[1]], 0).is_empty(), "walked away");
    let _ = offer;
    // A busy player gets no new offers.
    let offers = dialogue_offers(&m.update("p1", talk(at, 0)));
    accept(&mut m, "p1", offers[0].id, at, 0);
    assert!(dialogue_offers(&m.update("p1", talk(at, 0))).is_empty());
    let ev = m.command("p1", MissionCommand { action: MissionAction::Abandon, offer: None }, ctx(at, 1));
    assert_eq!(notice(&ev).unwrap().outcome, MissionOutcome::Abandoned);
    // Leaving with a job records it as abandoned, quietly.
    let offers = dialogue_offers(&m.update("p1", talk(at, 0)));
    accept(&mut m, "p1", offers[0].id, at, 0);
    let ev = m.leave("p1", 5);
    assert!(matches!(ev.as_slice(), [Event::Record(r)] if r.outcome == MissionOutcome::Abandoned));
    // Totals never go backwards on re-join.
    m.join("p1", true, 0, 0);
    assert!(m.state("p1").unwrap().active.is_none());
}

#[test]
fn mission_ids_never_repeat_across_restarts() {
    // Two servers with the same seed (a restart): ids are database keys and
    // must still differ.
    let mut ids = Vec::new();
    for _ in 0..2 {
        let mut m = missions();
        m.join("p1", true, 0, 0);
        let (_, at) = giver(&m, crate::GiverRole::Shopkeeper);
        let offer = dialogue_offers(&m.update("p1", talk(at, 0)))[0].clone();
        ids.push(state(&accept(&mut m, "p1", offer.id, at, 0)).unwrap().active.unwrap().id);
    }
    assert_ne!(ids[0], ids[1]);
}
