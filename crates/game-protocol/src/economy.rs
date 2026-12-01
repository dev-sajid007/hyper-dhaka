//! Economy: the item catalogue, wallets, shops and owned vehicles. Prices
//! and balances are integer taka; every decision is the server's.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::VehicleModel;

/// Longest item / vehicle id a client may send.
pub const MAX_ID_LEN: usize = 64;
/// Most of one item bought in a single command.
pub const MAX_BUY_QTY: u32 = 20;
/// Full stamina.
pub const STAMINA_MAX: f32 = 100.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum ItemKind {
    /// Eaten or drunk from the inventory: restores stamina.
    Food,
    Shirt,
    Trousers,
    /// Buying one adds a vehicle you own.
    Vehicle,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ItemDef {
    pub id: String,
    pub name: String,
    pub kind: ItemKind,
    pub price: u32,
    /// Food: stamina restored.
    #[serde(default)]
    pub stamina: u32,
    /// Clothing: palette colour (sRGB 0–1).
    #[ts(optional = nullable)]
    pub colour: Option<[f32; 3]>,
    /// Vehicles: the model bought.
    #[ts(optional = nullable)]
    pub vehicle: Option<VehicleModel>,
}

/// What a player wears (catalogue ids); `None` = default look.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Outfit {
    #[ts(optional = nullable)]
    pub shirt: Option<String>,
    #[ts(optional = nullable)]
    pub trousers: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct InventoryEntry {
    pub item: String,
    pub qty: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct OwnedVehicle {
    pub id: String,
    pub model: VehicleModel,
    pub colour: u8,
    /// Entity in the world, if called.
    #[ts(optional = nullable)]
    pub entity: Option<u32>,
}

/// S→C: the player's money, belongings and stamina.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WalletState {
    #[ts(type = "number")]
    pub balance: u64,
    pub inventory: Vec<InventoryEntry>,
    pub outfit: Outfit,
    pub stamina: f32,
    pub vehicles: Vec<OwnedVehicle>,
    /// Progress is stored (accounts) rather than kept for this session only.
    pub persistent: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum ShopKind {
    TeaStall,
    Clothing,
    VehicleDealer,
}

/// S→C when the player talks to a shopkeeper.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ShopView {
    pub shop: u32,
    pub name: String,
    pub kind: ShopKind,
    /// Catalogue ids for sale here.
    pub items: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum ShopAction {
    /// Buy `qty` of `item` from the shop being talked to.
    Buy,
    /// Eat / drink one `item` from the inventory.
    Use,
    /// Wear clothing `item` from the inventory.
    Equip,
    /// Bring owned vehicle `vehicle` to where you stand.
    CallVehicle,
    /// Close the shop panel.
    Close,
}

/// C→S shop / inventory command.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ShopCommand {
    pub action: ShopAction,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub item: Option<String>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub qty: Option<u32>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub vehicle: Option<String>,
}

impl ShopCommand {
    /// Stateless checks on client-supplied fields.
    pub fn validate(&self) -> Result<(), &'static str> {
        let ok_id = |s: &Option<String>| {
            s.as_ref().is_none_or(|v| {
                !v.is_empty()
                    && v.len() <= MAX_ID_LEN
                    && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            })
        };
        if !ok_id(&self.item) || !ok_id(&self.vehicle) {
            return Err("bad id");
        }
        if self.qty.is_some_and(|q| q == 0 || q > MAX_BUY_QTY) {
            return Err("bad quantity");
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum ToastTone {
    Info,
    Good,
    Bad,
}

/// S→C short message for the player ("Bought 2 × cha", "Not enough money").
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Toast {
    pub text: String,
    pub tone: ToastTone,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_are_validated() {
        let c = |item: Option<&str>, qty: Option<u32>| ShopCommand {
            action: ShopAction::Buy,
            item: item.map(String::from),
            qty,
            vehicle: None,
        };
        assert!(c(Some("cha"), Some(2)).validate().is_ok());
        assert!(c(Some("shirt-sky_blue"), None).validate().is_ok());
        assert!(c(Some("../etc"), Some(1)).validate().is_err());
        assert!(c(Some(""), Some(1)).validate().is_err());
        assert!(c(Some(&"x".repeat(65)), Some(1)).validate().is_err());
        assert!(c(Some("cha"), Some(0)).validate().is_err());
        assert!(c(Some("cha"), Some(21)).validate().is_err());
    }
}
