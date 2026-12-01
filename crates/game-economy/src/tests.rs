use game_protocol::{ItemKind, Poi, PoiKind, ShopKind, Vec3, WalkGraph, STAMINA_MAX};
use rand::rngs::StdRng;
use rand::SeedableRng;

use crate::*;

fn item(id: &str) -> ItemDef {
    catalog().into_iter().find(|i| i.id == id).unwrap()
}

fn rng() -> StdRng {
    StdRng::seed_from_u64(3)
}

#[test]
fn catalogue_is_consistent() {
    let c = catalog();
    let mut ids: Vec<&str> = c.iter().map(|i| i.id.as_str()).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), c.len(), "unique ids");
    for i in &c {
        assert!(i.price > 0 && i.id.len() <= game_protocol::MAX_ID_LEN);
        match i.kind {
            ItemKind::Food => assert!(i.stamina > 0),
            ItemKind::Shirt | ItemKind::Trousers => assert!(i.colour.is_some()),
            ItemKind::Vehicle => assert!(i.vehicle.is_some()),
        }
    }
    for k in [ShopKind::TeaStall, ShopKind::Clothing, ShopKind::VehicleDealer] {
        assert!(!stock(k).is_empty());
    }
}

#[test]
fn buying_checks_stock_money_and_duplicates() {
    let mut r = rng();
    let mut w = Wallet::new(100, true);
    let tea = stock(ShopKind::TeaStall);
    let cloth = stock(ShopKind::Clothing);
    // Three cha: ৳45.
    let op = w.buy(&item("cha"), 3, &tea, &mut r).unwrap();
    assert!(matches!(op, Op::Purchase { ref item, qty: 3, cost: 45, .. } if item == "cha"));
    assert_eq!((w.balance, w.inventory["cha"]), (55, 3));
    assert_eq!(w.buy(&item("shirt-sky"), 1, &tea, &mut r), Err(EconomyError::NotForSale));
    assert_eq!(w.buy(&item("biryani"), 1, &tea, &mut r), Err(EconomyError::NotEnoughMoney));
    assert_eq!(w.balance, 55, "a refused purchase costs nothing");
    // Clothing: one of each, quantity ignored.
    let mut w = Wallet::new(1000, true);
    w.buy(&item("lungi-check"), 5, &cloth, &mut r).unwrap();
    assert_eq!((w.balance, w.inventory["lungi-check"]), (750, 1));
    assert_eq!(w.buy(&item("lungi-check"), 1, &cloth, &mut r), Err(EconomyError::AlreadyOwned));
    // Keys are unique.
    let a = w.buy(&item("shirt-sky"), 1, &cloth, &mut r).unwrap();
    let b = w.credit(10, "k".into(), "test");
    assert!(matches!((a, b), (Op::Purchase { key: k1, .. }, Op::Credit { key: k2, .. }) if k1 != k2));
}

#[test]
fn vehicles_become_owned() {
    let mut r = rng();
    let mut w = Wallet::new(20_000, true);
    let op = w.buy(&item("vehicle-cng"), 3, &stock(ShopKind::VehicleDealer), &mut r).unwrap();
    assert!(matches!(op, Op::VehicleBought { model: VehicleModel::Cng, cost: 12_000, .. }));
    assert_eq!((w.balance, w.vehicles.len()), (8_000, 1));
    assert!(w.inventory.is_empty());
    assert_eq!(
        w.buy(&item("vehicle-car"), 1, &stock(ShopKind::VehicleDealer), &mut r),
        Err(EconomyError::NotEnoughMoney)
    );
}

#[test]
fn food_restores_stamina_and_clothing_toggles() {
    let mut r = rng();
    let mut w = Wallet::new(1000, false);
    w.buy(&item("singara"), 2, &stock(ShopKind::TeaStall), &mut r).unwrap();
    assert_eq!(w.use_item(&item("singara"), &mut r), Err(EconomyError::NotHungry));
    w.stamina = 50.0;
    w.use_item(&item("singara"), &mut r).unwrap();
    assert_eq!((w.stamina, w.inventory["singara"]), (65.0, 1));
    w.use_item(&item("singara"), &mut r).unwrap();
    assert!(!w.inventory.contains_key("singara"));
    assert_eq!(w.use_item(&item("singara"), &mut r), Err(EconomyError::NotOwned));
    assert_eq!(w.use_item(&item("shirt-sky"), &mut r), Err(EconomyError::WrongKind));

    assert_eq!(w.equip(&item("shirt-sky")), Err(EconomyError::NotOwned));
    w.buy(&item("shirt-sky"), 1, &stock(ShopKind::Clothing), &mut r).unwrap();
    w.buy(&item("trousers-navy"), 1, &stock(ShopKind::Clothing), &mut r).unwrap();
    w.equip(&item("shirt-sky")).unwrap();
    let op = w.equip(&item("trousers-navy")).unwrap();
    assert!(
        matches!(op, Op::Equip { ref outfit } if outfit.shirt.as_deref() == Some("shirt-sky") && outfit.trousers.as_deref() == Some("trousers-navy"))
    );
    w.equip(&item("shirt-sky")).unwrap();
    assert_eq!(w.outfit.shirt, None, "equipping again takes it off");
    assert_eq!(w.equip(&item("cha")), Err(EconomyError::NotOwned));
}

#[test]
fn sprinting_drains_stamina_with_recovery_hysteresis() {
    let mut w = Wallet::new(0, false);
    // 10 s of sprinting empties it.
    for _ in 0..300 {
        w.tick_stamina(1.0 / 30.0, true);
    }
    assert!(w.stamina < 0.5 && !w.can_sprint());
    // Needs 15 before sprinting again (≈ 3.75 s of rest).
    for _ in 0..90 {
        w.tick_stamina(1.0 / 30.0, true);
    }
    assert!(!w.can_sprint(), "still recovering at {}", w.stamina);
    for _ in 0..30 {
        w.tick_stamina(1.0 / 30.0, false);
    }
    assert!(w.can_sprint() && w.stamina >= SPRINT_RECOVER);
    assert!(w.stamina <= STAMINA_MAX);
}

#[test]
fn debits_never_overdraw() {
    let mut w = Wallet::new(100, true);
    assert_eq!(w.debit(150, "a".into(), "errand"), Err(EconomyError::NotEnoughMoney));
    assert!(w.debit(60, "b".into(), "errand").is_ok());
    assert_eq!(w.balance, 40);
    w.credit(25, "c".into(), "mission");
    assert_eq!(w.state().balance, 65);
}

#[test]
fn shops_are_placed_near_the_spawn_away_from_givers() {
    let mut nodes = Vec::new();
    let mut pois = Vec::new();
    for (k, kind) in [PoiKind::Shop, PoiKind::Shop, PoiKind::Shop, PoiKind::Work, PoiKind::Work].into_iter().enumerate()
    {
        let x = 10.0 * k as f32;
        nodes.push([x, 3.0]);
        pois.push(Poi { kind, node: k as u32, door: [x, 0.0] });
    }
    let walk = WalkGraph { format_version: 1, nodes, edges: vec![], pois };
    let shops = place_shops(&walk, &[Vec3::ZERO], &[[0.0, 0.0]], &mut rng());
    let kinds: Vec<ShopKind> = shops.iter().map(|s| s.kind).collect();
    assert_eq!(kinds, vec![ShopKind::TeaStall, ShopKind::Clothing, ShopKind::VehicleDealer]);
    assert!(shops.iter().all(|s| s.pos[0] > 5.0), "the giver's door is avoided");
    assert!((shops[0].pos[1] - 1.0).abs() < 1e-4, "a step out of the door");
}
