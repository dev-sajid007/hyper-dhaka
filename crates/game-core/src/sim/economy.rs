//! Wallets, shops, owned vehicles and character checkpoints. The wallet in
//! memory is authoritative while the player is connected (one session per
//! account); every change is also queued for the database writer, which
//! applies it idempotently.

use std::collections::HashMap;

use bevy_ecs::prelude::*;
use game_economy::{catalog, place_shops, stock, Op, ShopSite, Wallet};
use game_protocol::{
    ItemDef, Outfit, OwnedVehicle, PlayerId, ServerMessage, ShopAction, ShopCommand, ShopView, Toast, ToastTone, Vec3,
    VehicleModel, WalkGraph, STAMINA_MAX,
};
use rand::rngs::StdRng;

use super::{Identity, Kinematics, NpcInfo, Physics, Seat, Simulation, Vehicle};

/// How close (m) a player on foot must be to a shopkeeper.
pub const SHOP_RADIUS: f32 = 3.0;
/// Character checkpoints (s) and wallet refreshes for the HUD (s).
const CHECKPOINT_S: u32 = 30;
const WALLET_REFRESH_S: u32 = 2;

/// What a player brings into the world: money, belongings, look and where
/// they left off. Accounts load it from the database; guests start fresh.
#[derive(Debug, Clone, PartialEq)]
pub struct Profile {
    /// Character id (accounts); `None` = session only.
    pub character: Option<String>,
    pub balance: u64,
    pub inventory: Vec<(String, u32)>,
    pub outfit: Outfit,
    pub stamina: f32,
    /// (vehicle id, model, colour)
    pub vehicles: Vec<(String, VehicleModel, u8)>,
    /// Last checkpoint: feet position and facing.
    pub resume: Option<(Vec3, f32)>,
}

impl Profile {
    pub fn guest() -> Self {
        Self {
            character: None,
            balance: game_economy::STARTING_GRANT,
            inventory: Vec::new(),
            outfit: Outfit::default(),
            stamina: STAMINA_MAX,
            vehicles: Vec::new(),
            resume: None,
        }
    }

    pub(super) fn wallet(&self) -> Wallet {
        let mut w = Wallet::new(self.balance, self.character.is_some());
        w.inventory = self.inventory.iter().cloned().collect();
        w.outfit = self.outfit.clone();
        w.stamina = self.stamina.clamp(0.0, STAMINA_MAX);
        w.vehicles = self
            .vehicles
            .iter()
            .map(|(id, model, colour)| OwnedVehicle { id: id.clone(), model: *model, colour: *colour, entity: None })
            .collect();
        w
    }
}

#[derive(Component, Debug, Clone)]
pub struct Purse(pub Wallet);

/// A change for the database writer (accounts only).
#[derive(Debug, Clone, PartialEq)]
pub enum EconomyWrite {
    Op { character: String, op: Op },
    Checkpoint { character: String, pos: Vec3, facing: f32, stamina: f32 },
}

pub(super) struct Shops {
    pub sites: Vec<(ShopSite, u32)>,
    pub catalog: HashMap<String, ItemDef>,
    /// Shop each player is talking to.
    pub talking: HashMap<PlayerId, usize>,
}

impl Simulation {
    /// Place the shops (after the mission givers, avoiding their doors).
    pub(super) fn enable_shops(&mut self, walk: &WalkGraph, avoid: &[[f32; 2]], rng: &mut StdRng) {
        let sites = place_shops(walk, &self.spawns, avoid, rng);
        let mut placed = Vec::new();
        for site in sites {
            let info = NpcInfo { look: site.look, activity: game_protocol::NpcActivity::Idle, giver: true };
            if let Some((id, e)) = self.spawn_static_npc(info, site.pos, site.facing, Some(site.name.clone())) {
                self.mission_npcs.insert(format!("shop-{}", placed.len()), (id, e, None));
                placed.push((site, id));
            }
        }
        self.shops = Some(Shops {
            sites: placed,
            catalog: catalog().into_iter().map(|i| (i.id.clone(), i)).collect(),
            talking: HashMap::new(),
        });
    }

    pub(super) fn toast(&mut self, player: PlayerId, text: impl Into<String>, tone: ToastTone) {
        self.player_msgs.push((player, ServerMessage::Toast(Toast { text: text.into(), tone })));
    }

    pub(super) fn send_wallet(&mut self, player: PlayerId) {
        let Some(&e) = self.players.get(&player) else { return };
        if let Some(p) = self.world.get::<Purse>(e) {
            let st = p.0.state();
            self.player_msgs.push((player, ServerMessage::Wallet(st)));
        }
    }

    /// Queue `op` for the database (accounts only).
    pub(super) fn persist(&mut self, e: Entity, op: Op) {
        let character = self.world.get::<Identity>(e).and_then(|i| i.profile.character.clone());
        if let Some(character) = character {
            self.economy_writes.push(EconomyWrite::Op { character, op });
        }
    }

    /// Open the shop near the player, if any. Returns true if one opened.
    pub(super) fn open_shop(&mut self, player: PlayerId, pos: [f32; 2]) -> bool {
        let Some(shops) = self.shops.as_mut() else { return false };
        let near = shops
            .sites
            .iter()
            .enumerate()
            .filter(|(_, (s, _))| (s.pos[0] - pos[0]).hypot(s.pos[1] - pos[1]) <= SHOP_RADIUS)
            .map(|(i, _)| i)
            .next();
        let Some(i) = near else { return false };
        shops.talking.insert(player, i);
        let site = &shops.sites[i].0;
        let view = ShopView { shop: i as u32, name: site.name.clone(), kind: site.kind, items: stock(site.kind) };
        self.player_msgs.push((player, ServerMessage::Shop(view)));
        self.send_wallet(player);
        true
    }

    /// A shop / inventory command from `player`.
    pub fn shop_command(&mut self, player: PlayerId, cmd: ShopCommand) {
        let Some(&e) = self.players.get(&player) else { return };
        if cmd.validate().is_err() || self.shops.is_none() {
            return;
        }
        let item = cmd.item.as_ref().and_then(|id| self.shops.as_ref().unwrap().catalog.get(id).cloned());
        match cmd.action {
            ShopAction::Close => {
                self.shops.as_mut().unwrap().talking.remove(&player);
            }
            ShopAction::Buy => self.buy(player, e, item, cmd.qty.unwrap_or(1)),
            ShopAction::Use | ShopAction::Equip => {
                let Some(item) = item else { return };
                let mut rng = std::mem::replace(&mut self.econ_rng, rand::SeedableRng::seed_from_u64(0));
                let result = {
                    let Some(mut purse) = self.world.get_mut::<Purse>(e) else { return };
                    if cmd.action == ShopAction::Use {
                        purse.0.use_item(&item, &mut rng)
                    } else {
                        purse.0.equip(&item)
                    }
                };
                self.econ_rng = rng;
                match result {
                    Ok(op) => {
                        let text = match (&op, cmd.action) {
                            (_, ShopAction::Use) => format!("{} — stamina restored", item.name),
                            (Op::Equip { outfit }, _)
                                if outfit.shirt.as_deref() == Some(&item.id)
                                    || outfit.trousers.as_deref() == Some(&item.id) =>
                            {
                                format!("Wearing the {}", item.name.to_lowercase())
                            }
                            _ => format!("Took off the {}", item.name.to_lowercase()),
                        };
                        self.persist(e, op);
                        self.toast(player, text, ToastTone::Good);
                    }
                    Err(err) => self.toast(player, err.to_string(), ToastTone::Bad),
                }
                self.send_wallet(player);
            }
            ShopAction::CallVehicle => {
                let Some(id) = cmd.vehicle else { return };
                match self.summon_vehicle(e, &id) {
                    Ok(()) => self.toast(player, "Your vehicle is here.", ToastTone::Good),
                    Err(why) => self.toast(player, why, ToastTone::Bad),
                }
                self.send_wallet(player);
            }
        }
    }

    fn buy(&mut self, player: PlayerId, e: Entity, item: Option<ItemDef>, qty: u32) {
        let Some(item) = item else { return };
        let shops = self.shops.as_ref().unwrap();
        // Only from the shop being talked to, and only while still there.
        let Some(&shop) = shops.talking.get(&player) else { return };
        let site = shops.sites[shop].0.clone();
        let pos = self.world.get::<Kinematics>(e).map(|k| k.0.position).unwrap_or(Vec3::ZERO);
        if (site.pos[0] - pos.x).hypot(site.pos[1] - pos.z) > SHOP_RADIUS + 3.0 {
            self.shops.as_mut().unwrap().talking.remove(&player);
            return;
        }
        let stock = stock(site.kind);
        let mut rng = std::mem::replace(&mut self.econ_rng, rand::SeedableRng::seed_from_u64(0));
        let result = self.world.get_mut::<Purse>(e).map(|mut p| p.0.buy(&item, qty, &stock, &mut rng));
        self.econ_rng = rng;
        match result {
            Some(Ok(op)) => {
                let text = match &op {
                    Op::Purchase { qty, cost, .. } if *qty > 1 => format!("Bought {qty} × {} for ৳{cost}", item.name),
                    Op::Purchase { cost, .. } => format!("Bought {} for ৳{cost}", item.name),
                    Op::VehicleBought { cost, .. } => format!("Bought a {} for ৳{cost}", item.name),
                    _ => String::new(),
                };
                let vehicle = if let Op::VehicleBought { vehicle, .. } = &op { Some(vehicle.clone()) } else { None };
                self.persist(e, op);
                self.toast(player, text, ToastTone::Good);
                if let Some(v) = vehicle {
                    if self.summon_vehicle(e, &v).is_err() {
                        self.toast(player, "Call it from your inventory when there is room.", ToastTone::Info);
                    }
                }
            }
            Some(Err(err)) => self.toast(player, err.to_string(), ToastTone::Bad),
            None => {}
        }
        self.send_wallet(player);
    }

    /// Bring an owned vehicle beside its owner (replacing it if already out).
    pub(super) fn summon_vehicle(&mut self, e: Entity, vehicle: &str) -> Result<(), &'static str> {
        let Some(owner) = self.world.get::<Identity>(e).map(|i| i.key.clone()) else { return Err("No player.") };
        if self.world.get::<Seat>(e).is_some_and(|s| s.0.is_some()) {
            return Err("Get out of the vehicle first.");
        }
        let Some(owned) =
            self.world.get::<Purse>(e).and_then(|p| p.0.vehicles.iter().find(|v| v.id == vehicle).cloned())
        else {
            return Err("You don't own that vehicle.");
        };
        if let Some(old) = owned.entity {
            if let Some(&ve) = self.vehicles.get(&old) {
                if self.world.get::<Vehicle>(ve).is_some_and(|v| v.driver.is_some()) {
                    return Err("Someone is in it.");
                }
            }
            self.despawn_vehicle(old);
        }
        let k = self.world.get::<Kinematics>(e).ok_or("No player.")?.0;
        let spec = game_vehicle::spec(owned.model);
        let (fx, fz) = (-k.facing.sin(), -k.facing.cos());
        let (rx, rz) = (-fz, fx);
        // Beside, behind, then further out.
        let mut spots = Vec::new();
        for d in [spec.width / 2.0 + 1.6, spec.width / 2.0 + 3.0, spec.length / 2.0 + 2.5] {
            for (dx, dz) in [(rx, rz), (-rx, -rz), (-fx, -fz), (fx, fz)] {
                spots.push(Vec3::new(k.position.x + dx * d, 0.0, k.position.z + dz * d));
            }
        }
        for at in spots {
            let id = self.spawn_vehicle(spec.clone(), at, k.facing);
            let clear = {
                let physics = &self.world.resource::<Physics>().0;
                physics.vehicle_pose_clear(id, at, k.facing, &[]) && physics.vehicle_static_clear(id, at, k.facing)
            };
            if !clear {
                if let Some(ve) = self.vehicles.remove(&id) {
                    self.world.resource_mut::<Physics>().0.remove_vehicle(id);
                    self.world.despawn(ve);
                }
                continue;
            }
            if let Some(&ve) = self.vehicles.get(&id) {
                if let Some(mut v) = self.world.get_mut::<Vehicle>(ve) {
                    v.owner = Some(owner.clone());
                    v.owned_id = Some(owned.id.clone());
                    v.colour = Some(owned.colour);
                }
            }
            if let Some(mut p) = self.world.get_mut::<Purse>(e) {
                if let Some(v) = p.0.vehicles.iter_mut().find(|v| v.id == vehicle) {
                    v.entity = Some(id);
                }
            }
            return Ok(());
        }
        Err("No room here for your vehicle.")
    }

    /// Owned vehicles leave the world with their owner.
    pub(super) fn park_owned_vehicles(&mut self, e: Entity) {
        let ids: Vec<u32> = self
            .world
            .get::<Purse>(e)
            .map(|p| p.0.vehicles.iter().filter_map(|v| v.entity).collect())
            .unwrap_or_default();
        for id in ids {
            self.despawn_vehicle(id);
        }
    }

    /// Wallet refreshes and character checkpoints.
    pub(super) fn step_economy(&mut self) {
        let refresh = self.tick.is_multiple_of(self.tick_hz * WALLET_REFRESH_S);
        let checkpoint = self.tick.is_multiple_of(self.tick_hz * CHECKPOINT_S) && self.tick > 0;
        if !refresh && !checkpoint {
            return;
        }
        let players: Vec<(PlayerId, Entity)> = self.players.iter().map(|(p, e)| (*p, *e)).collect();
        for (p, e) in players {
            if refresh {
                self.send_wallet(p);
            }
            if checkpoint {
                self.checkpoint(e);
            }
        }
    }

    pub(super) fn checkpoint(&mut self, e: Entity) {
        let Some(character) = self.world.get::<Identity>(e).and_then(|i| i.profile.character.clone()) else { return };
        let (Some(k), Some(p)) = (self.world.get::<Kinematics>(e), self.world.get::<Purse>(e)) else { return };
        let write = EconomyWrite::Checkpoint { character, pos: k.0.position, facing: k.0.facing, stamina: p.0.stamina };
        self.economy_writes.push(write);
    }

    /// Credit mission pay (idempotent by mission id) or take errand money.
    pub(super) fn mission_money(&mut self, player: PlayerId, credit: bool, amount: u64, key: String, reason: &str) {
        let Some(&e) = self.players.get(&player) else { return };
        let op = {
            let Some(mut p) = self.world.get_mut::<Purse>(e) else { return };
            if credit {
                Some(p.0.credit(amount, key, reason))
            } else {
                p.0.debit(amount, key, reason).ok()
            }
        };
        if let Some(op) = op {
            self.persist(e, op);
            self.send_wallet(player);
        }
    }

    /// Changes for the database since the last call.
    pub fn take_economy_writes(&mut self) -> Vec<EconomyWrite> {
        std::mem::take(&mut self.economy_writes)
    }

    /// A player's wallet (tests and diagnostics).
    pub fn wallet_of(&self, player: PlayerId) -> Option<Wallet> {
        self.players.get(&player).and_then(|&e| self.world.get::<Purse>(e)).map(|p| p.0.clone())
    }

    /// Number of shops in the world.
    pub fn shop_count(&self) -> usize {
        self.shops.as_ref().map_or(0, |s| s.sites.len())
    }
}

/// Seen by entity_states: a player's outfit when anything is worn.
pub(super) fn outfit_of(p: Option<&Purse>) -> Option<Outfit> {
    p.map(|p| p.0.outfit.clone()).filter(|o| o.shirt.is_some() || o.trousers.is_some())
}
