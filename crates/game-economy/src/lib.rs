//! Economy rules. Pure: wallets live in the simulation, which applies the
//! operations returned here and hands them to the persistence writer. Every
//! operation that moves money carries a unique idempotency key, so the
//! database applies it at most once.

use std::collections::BTreeMap;

use game_protocol::{
    InventoryEntry, ItemDef, ItemKind, Outfit, OwnedVehicle, PoiKind, ShopKind, Vec3, VehicleModel, WalkGraph,
    WalletState, STAMINA_MAX,
};
use rand::Rng;

/// Taka every new character starts with.
pub const STARTING_GRANT: u64 = 500;
/// Stamina used per second of sprinting, and regained per second otherwise.
pub const SPRINT_DRAIN: f32 = 10.0;
pub const STAMINA_REGEN: f32 = 4.0;
/// After running out, sprinting is possible again from this much.
pub const SPRINT_RECOVER: f32 = 15.0;

fn food(id: &str, name: &str, price: u32, stamina: u32) -> ItemDef {
    ItemDef { id: id.into(), name: name.into(), kind: ItemKind::Food, price, stamina, colour: None, vehicle: None }
}

fn cloth(id: &str, name: &str, kind: ItemKind, price: u32, colour: [f32; 3]) -> ItemDef {
    ItemDef { id: id.into(), name: name.into(), kind, price, stamina: 0, colour: Some(colour), vehicle: None }
}

fn vehicle(id: &str, name: &str, price: u32, model: VehicleModel) -> ItemDef {
    ItemDef {
        id: id.into(),
        name: name.into(),
        kind: ItemKind::Vehicle,
        price,
        stamina: 0,
        colour: None,
        vehicle: Some(model),
    }
}

/// Everything for sale. Ids are stable: they are stored in the database.
pub fn catalog() -> Vec<ItemDef> {
    vec![
        food("cha", "Cha (milk tea)", 15, 20),
        food("singara", "Singara", 10, 15),
        food("jhalmuri", "Jhalmuri", 25, 30),
        food("fuchka", "Fuchka", 40, 40),
        food("biryani", "Kacchi biryani", 160, 100),
        cloth("shirt-white", "White panjabi", ItemKind::Shirt, 450, [0.94, 0.93, 0.88]),
        cloth("shirt-sky", "Sky-blue shirt", ItemKind::Shirt, 350, [0.55, 0.72, 0.86]),
        cloth("shirt-maroon", "Maroon shirt", ItemKind::Shirt, 350, [0.52, 0.14, 0.16]),
        cloth("shirt-green", "Bottle-green shirt", ItemKind::Shirt, 350, [0.13, 0.36, 0.22]),
        cloth("shirt-mustard", "Mustard kurta", ItemKind::Shirt, 300, [0.82, 0.62, 0.16]),
        cloth("shirt-black", "Black T-shirt", ItemKind::Shirt, 400, [0.08, 0.08, 0.09]),
        cloth("trousers-navy", "Navy trousers", ItemKind::Trousers, 400, [0.1, 0.14, 0.3]),
        cloth("trousers-black", "Black jeans", ItemKind::Trousers, 400, [0.07, 0.07, 0.08]),
        cloth("trousers-khaki", "Khaki trousers", ItemKind::Trousers, 350, [0.6, 0.53, 0.38]),
        cloth("lungi-check", "Checked lungi", ItemKind::Trousers, 250, [0.2, 0.32, 0.55]),
        vehicle("vehicle-cng", "CNG auto-rickshaw", 12_000, VehicleModel::Cng),
        vehicle("vehicle-car", "Compact car", 45_000, VehicleModel::Car),
        vehicle("vehicle-bus", "City bus", 150_000, VehicleModel::Bus),
    ]
}

/// What each shop sells.
pub fn stock(kind: ShopKind) -> Vec<String> {
    catalog()
        .into_iter()
        .filter(|i| match kind {
            ShopKind::TeaStall => i.kind == ItemKind::Food,
            ShopKind::Clothing => matches!(i.kind, ItemKind::Shirt | ItemKind::Trousers),
            ShopKind::VehicleDealer => i.kind == ItemKind::Vehicle,
        })
        .map(|i| i.id)
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum EconomyError {
    #[error("That is not for sale here.")]
    NotForSale,
    #[error("Not enough money.")]
    NotEnoughMoney,
    #[error("You already have that.")]
    AlreadyOwned,
    #[error("You don't have that.")]
    NotOwned,
    #[error("You can't do that with this item.")]
    WrongKind,
    #[error("You're not hungry.")]
    NotHungry,
}

/// A change to persist. `key` makes it idempotent.
#[derive(Debug, Clone, PartialEq)]
pub enum Op {
    /// Pay `cost` and add `qty` of `item`.
    Purchase {
        key: String,
        item: String,
        qty: u32,
        cost: u64,
    },
    /// Pay `cost` for a new vehicle.
    VehicleBought {
        key: String,
        vehicle: String,
        model: VehicleModel,
        colour: u8,
        cost: u64,
    },
    /// Remove one `item` (eaten).
    Consume {
        key: String,
        item: String,
    },
    /// Money in (mission pay) or out (errand shopping).
    Credit {
        key: String,
        amount: u64,
        reason: String,
    },
    Debit {
        key: String,
        amount: u64,
        reason: String,
    },
    /// Clothing worn.
    Equip {
        outfit: Outfit,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Wallet {
    pub balance: u64,
    pub inventory: BTreeMap<String, u32>,
    pub outfit: Outfit,
    pub stamina: f32,
    pub vehicles: Vec<OwnedVehicle>,
    pub persistent: bool,
    exhausted: bool,
}

fn new_key(rng: &mut impl Rng) -> String {
    format!("{:016x}{:016x}", rng.gen::<u64>(), rng.gen::<u64>())
}

impl Wallet {
    pub fn new(balance: u64, persistent: bool) -> Self {
        Self {
            balance,
            inventory: BTreeMap::new(),
            outfit: Outfit::default(),
            stamina: STAMINA_MAX,
            vehicles: Vec::new(),
            persistent,
            exhausted: false,
        }
    }

    pub fn state(&self) -> WalletState {
        WalletState {
            balance: self.balance,
            inventory: self
                .inventory
                .iter()
                .map(|(item, qty)| InventoryEntry { item: item.clone(), qty: *qty })
                .collect(),
            outfit: self.outfit.clone(),
            stamina: (self.stamina * 10.0).round() / 10.0,
            vehicles: self.vehicles.clone(),
            persistent: self.persistent,
        }
    }

    /// Buy `qty` of `item`, which must be in `stock`.
    pub fn buy(&mut self, item: &ItemDef, qty: u32, stock: &[String], rng: &mut impl Rng) -> Result<Op, EconomyError> {
        if !stock.contains(&item.id) {
            return Err(EconomyError::NotForSale);
        }
        let clothing = matches!(item.kind, ItemKind::Shirt | ItemKind::Trousers);
        let qty = if clothing || item.kind == ItemKind::Vehicle { 1 } else { qty.max(1) };
        if clothing && self.inventory.contains_key(&item.id) {
            return Err(EconomyError::AlreadyOwned);
        }
        let cost = u64::from(item.price) * u64::from(qty);
        if cost > self.balance {
            return Err(EconomyError::NotEnoughMoney);
        }
        self.balance -= cost;
        let key = new_key(rng);
        if let (ItemKind::Vehicle, Some(model)) = (item.kind, item.vehicle) {
            let id = new_key(rng);
            let colour = rng.gen_range(0..8);
            self.vehicles.push(OwnedVehicle { id: id.clone(), model, colour, entity: None });
            return Ok(Op::VehicleBought { key, vehicle: id, model, colour, cost });
        }
        *self.inventory.entry(item.id.clone()).or_default() += qty;
        Ok(Op::Purchase { key, item: item.id.clone(), qty, cost })
    }

    /// Eat or drink one `item`.
    pub fn use_item(&mut self, item: &ItemDef, rng: &mut impl Rng) -> Result<Op, EconomyError> {
        if item.kind != ItemKind::Food {
            return Err(EconomyError::WrongKind);
        }
        let have = self.inventory.get(&item.id).copied().unwrap_or(0);
        if have == 0 {
            return Err(EconomyError::NotOwned);
        }
        if self.stamina >= STAMINA_MAX - 0.5 {
            return Err(EconomyError::NotHungry);
        }
        if have == 1 {
            self.inventory.remove(&item.id);
        } else {
            self.inventory.insert(item.id.clone(), have - 1);
        }
        self.stamina = (self.stamina + item.stamina as f32).min(STAMINA_MAX);
        if self.stamina >= SPRINT_RECOVER {
            self.exhausted = false;
        }
        Ok(Op::Consume { key: new_key(rng), item: item.id.clone() })
    }

    /// Wear clothing `item` (or take it off if already worn).
    pub fn equip(&mut self, item: &ItemDef) -> Result<Op, EconomyError> {
        if !self.inventory.contains_key(&item.id) {
            return Err(EconomyError::NotOwned);
        }
        let slot = match item.kind {
            ItemKind::Shirt => &mut self.outfit.shirt,
            ItemKind::Trousers => &mut self.outfit.trousers,
            _ => return Err(EconomyError::WrongKind),
        };
        *slot = if slot.as_deref() == Some(item.id.as_str()) { None } else { Some(item.id.clone()) };
        Ok(Op::Equip { outfit: self.outfit.clone() })
    }

    pub fn credit(&mut self, amount: u64, key: String, reason: &str) -> Op {
        self.balance += amount;
        Op::Credit { key, amount, reason: reason.into() }
    }

    pub fn debit(&mut self, amount: u64, key: String, reason: &str) -> Result<Op, EconomyError> {
        if amount > self.balance {
            return Err(EconomyError::NotEnoughMoney);
        }
        self.balance -= amount;
        Ok(Op::Debit { key, amount, reason: reason.into() })
    }

    /// Advance stamina by `dt` seconds; returns whether sprinting is allowed
    /// (the caller ignores the sprint key otherwise).
    pub fn tick_stamina(&mut self, dt: f32, sprinting: bool) -> bool {
        let can = !self.exhausted && self.stamina > 0.0;
        if sprinting && can {
            self.stamina = (self.stamina - SPRINT_DRAIN * dt).max(0.0);
            if self.stamina == 0.0 {
                self.exhausted = true;
            }
        } else {
            self.stamina = (self.stamina + STAMINA_REGEN * dt).min(STAMINA_MAX);
            if self.stamina >= SPRINT_RECOVER {
                self.exhausted = false;
            }
        }
        can
    }

    pub fn can_sprint(&self) -> bool {
        !self.exhausted && self.stamina > 0.0
    }
}

/// A shop in the world.
#[derive(Debug, Clone)]
pub struct ShopSite {
    pub kind: ShopKind,
    pub name: String,
    pub pos: [f32; 2],
    pub facing: f32,
    pub look: u32,
}

fn dist(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// Shops near the first spawn: a tea stall and a clothing stall at shops,
/// a vehicle dealer at a workplace; never on a door in `avoid`.
pub fn place_shops(walk: &WalkGraph, spawns: &[Vec3], avoid: &[[f32; 2]], rng: &mut impl Rng) -> Vec<ShopSite> {
    let centre = spawns.first().map_or([0.0, 0.0], |s| [s.x, s.z]);
    let mut used: Vec<[f32; 2]> = avoid.to_vec();
    let mut out = Vec::new();
    for (kind, poi, name) in [
        (ShopKind::TeaStall, PoiKind::Shop, "Tea stall"),
        (ShopKind::Clothing, PoiKind::Shop, "Clothing stall"),
        (ShopKind::VehicleDealer, PoiKind::Work, "Vehicle dealer"),
    ] {
        let best = walk
            .pois
            .iter()
            .filter(|p| p.kind == poi && used.iter().all(|u| dist(*u, p.door) > 6.0))
            .min_by(|a, b| dist(a.door, centre).total_cmp(&dist(b.door, centre)));
        let Some(p) = best else { continue };
        let node = walk.nodes[p.node as usize];
        let d = dist(node, p.door);
        let pos = if d > 1.2 {
            [p.door[0] + (node[0] - p.door[0]) / d, p.door[1] + (node[1] - p.door[1]) / d]
        } else {
            p.door
        };
        used.push(p.door);
        out.push(ShopSite {
            kind,
            name: name.into(),
            pos,
            facing: (-(node[0] - pos[0])).atan2(-(node[1] - pos[1])),
            look: rng.gen::<u32>() & 0x00ff_ffff,
        });
    }
    out
}

#[cfg(test)]
mod tests;
