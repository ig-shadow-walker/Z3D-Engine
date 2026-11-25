//! `z3d.toml`'s `[navigation]`:
//!
//! ```toml
//! [navigation]
//! cell = 0.2                 # the mesh's detail: cell size in length units (default: half the smallest agent's radius; in 3D 0.05 to 0.3)
//! cell_height = 0.1          # vertical detail (3D)
//! tile = 64                  # cells per tile side: tiles rebuild on their own when things change
//! bounds = [[-50, -5, -50], [50, 20, 50]]   # where the mesh is (default: around what's walked on)
//! dimensions = 3             # 2 for top-down 2D games (default: as [physics], else 3)
//!
//! [navigation.agents.default] # each kind of agent gets a mesh of its own size
//! radius = 0.4
//! height = 1.8
//! climb = 0.3                # the highest step it walks up (a CharacterController's step_height)
//! slope = 45                 # the steepest slope, in degrees
//! avoid = ["water"]          # areas it never enters
//!
//! [navigation.areas]         # areas cost more to cross (1: like plain ground)
//! water = 4.0
//! mud = 2.0
//! ```
//!
//! A 2D game measures in its own units, pixels in most: an agent's default `radius` is 16 (and
//! `cell` 8), and the mesh covers only a margin around the colliders unless `bounds` says where
//! the floor is:
//!
//! ```toml
//! [navigation]
//! bounds = [[-640, -360], [640, 360]]   # the level's floor, in pixels
//! [navigation.agents.default]
//! radius = 14                           # half a guard's width
//! ```

use bevy::math::Vec3;

/// A kind of agent, from `[navigation.agents.<name>]`: each kind gets a mesh of its own size.
#[derive(Debug, Clone, PartialEq)]
pub struct AgentKind {
    pub name: String,
    /// How wide it is: the mesh keeps it this far from walls (default 0.4; 2D 16).
    pub radius: f32,
    /// How tall: it doesn't go under what's lower (3D; default 1.8).
    pub height: f32,
    /// The highest step it walks up (3D; default 0.3, a `CharacterController`'s `step_height`).
    pub climb: f32,
    /// The steepest slope it walks, in degrees (3D; default 45).
    pub slope: f32,
    /// Areas it never enters.
    pub avoid: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NavConfig {
    /// A top-down 2D game (`dimensions = 2`, or as `[physics]` says).
    pub two_d: bool,
    /// The mesh's detail: the size of a cell, in length units (pixels in 2D). Smaller follows
    /// walls more closely and takes longer to build (default: half the smallest radius).
    pub cell: f32,
    /// Vertical detail, in length units (3D).
    pub cell_height: f32,
    /// Cells per side of a tile (16 to 512, default 64): when something changes, only the
    /// tiles it touches are built again.
    pub tile: u32,
    /// Where the mesh is: from the lowest corner to the highest (default: around what's
    /// walked on, with a margin).
    pub bounds: Option<(Vec3, Vec3)>,
    /// The kinds of agent (`[navigation.agents.<name>]`; one `default` kind if none).
    pub kinds: Vec<AgentKind>,
    /// Named areas and their costs: area 1 is the first, and so on (0 is plain ground).
    pub areas: Vec<(String, f32)>,
}

impl NavConfig {
    /// Reads `[navigation]`; `physics_2d` when [physics] says the game is 2D.
    pub fn from_table(t: &toml::Table, physics_2d: bool) -> Result<NavConfig, String> {
        let known = ["cell", "cell_height", "tile", "bounds", "dimensions", "agents", "areas"];
        if let Some(k) = t.keys().find(|k| !known.contains(&k.as_str())) {
            return Err(format!("[navigation] has no `{k}`: it has {}", known.join(", ")));
        }
        let num = |v: &toml::Value| v.as_float().map(|f| f as f32).or_else(|| v.as_integer().map(|i| i as f32));
        let two_d = match t.get("dimensions") {
            None => physics_2d,
            Some(v) => match v.as_integer() {
                Some(2) => true,
                Some(3) => false,
                _ => return Err("[navigation] dimensions is 2 or 3".into()),
            },
        };
        let mut kinds = Vec::new();
        if let Some(agents) = t.get("agents") {
            let agents = agents.as_table().ok_or("[navigation.agents.<kind>] tables")?;
            for (name, a) in agents {
                let a = a.as_table().ok_or(format!("[navigation.agents.{name}] is a table"))?;
                let akeys = ["radius", "height", "climb", "slope", "avoid"];
                if let Some(k) = a.keys().find(|k| !akeys.contains(&k.as_str())) {
                    return Err(format!("[navigation.agents.{name}] has no `{k}`: it has {}", akeys.join(", ")));
                }
                let get = |key: &str, default: f32| -> Result<f32, String> {
                    match a.get(key) {
                        None => Ok(default),
                        Some(v) => num(v).filter(|n| *n >= 0.0).ok_or(format!("[navigation.agents.{name}] {key} is a number, 0 or more")),
                    }
                };
                let (r, h, c) = if two_d { (16.0, 1.0, 0.5) } else { (0.4, 1.8, 0.3) };
                let avoid = match a.get("avoid") {
                    None => Vec::new(),
                    Some(v) => v.as_array().ok_or("avoid is a list of areas")?.iter().map(|x| x.as_str().map(String::from).ok_or("avoid is a list of areas")).collect::<Result<_, _>>()?,
                };
                kinds.push(AgentKind { name: name.clone(), radius: get("radius", r)?, height: get("height", h)?, climb: get("climb", c)?, slope: get("slope", 45.0)?, avoid });
            }
        }
        if kinds.is_empty() {
            kinds.push(if two_d { AgentKind { name: "default".into(), radius: 16.0, height: 1.0, climb: 0.5, slope: 45.0, avoid: Vec::new() } } else { AgentKind { name: "default".into(), radius: 0.4, height: 1.8, climb: 0.3, slope: 45.0, avoid: Vec::new() } });
        }
        let mut areas = Vec::new();
        if let Some(a) = t.get("areas") {
            for (name, cost) in a.as_table().ok_or("[navigation.areas] is a table: name = cost")? {
                let cost = num(cost).filter(|c| *c >= 1.0).ok_or(format!("[navigation.areas] {name} is a cost, 1 or more"))?;
                areas.push((name.clone(), cost));
            }
            if areas.len() > 14 {
                return Err("[navigation.areas] has at most 14 areas".into());
            }
        }
        for k in &kinds {
            if let Some(bad) = k.avoid.iter().find(|a| !areas.iter().any(|(n, _)| n == *a)) {
                return Err(format!("[navigation.agents.{}] avoid: `{bad}` isn't one of [navigation.areas]", k.name));
            }
        }
        let smallest = kinds.iter().map(|k| k.radius).fold(f32::MAX, f32::min);
        let cell = match t.get("cell") {
            Some(v) => num(v).filter(|c| *c > 0.0).ok_or("[navigation] cell is a size above 0")?,
            None if two_d => (smallest / 2.0).max(1e-3),
            None => (smallest / 2.0).clamp(0.05, 0.3),
        };
        let cell_height = match t.get("cell_height") {
            Some(v) => num(v).filter(|c| *c > 0.0).ok_or("[navigation] cell_height is a size above 0")?,
            None if two_d => 0.25,
            None => (cell / 2.0).max(0.02),
        };
        let tile = match t.get("tile") {
            Some(v) => v.as_integer().filter(|t| (16..=512).contains(t)).ok_or("[navigation] tile is cells per side, 16 to 512")? as u32,
            None => 64,
        };
        let bounds = match t.get("bounds") {
            None => None,
            Some(v) => {
                let pair = v.as_array().filter(|p| p.len() == 2).ok_or("[navigation] bounds = [[min x, y, z], [max x, y, z]] (2D: [[x, y], [x, y]])")?;
                let point = |p: &toml::Value| -> Option<Vec3> {
                    let l = p.as_array()?;
                    match l.len() {
                        2 => Some(Vec3::new(num(&l[0])?, num(&l[1])?, 0.0)),
                        3 => Some(Vec3::new(num(&l[0])?, num(&l[1])?, num(&l[2])?)),
                        _ => None,
                    }
                };
                let (a, b) = (point(&pair[0]).ok_or("[navigation] bounds' points are [x, y, z] (2D: [x, y])")?, point(&pair[1]).ok_or("[navigation] bounds' points are [x, y, z]")?);
                Some((a.min(b), a.max(b)))
            }
        };
        Ok(NavConfig { two_d, cell, cell_height, tile, bounds, kinds, areas })
    }

    pub fn area(&self, name: &str) -> Option<u8> {
        if name.is_empty() || name == "ground" {
            return Some(0);
        }
        self.areas.iter().position(|(n, _)| n == name).map(|i| i as u8 + 1)
    }

    pub fn kind(&self, name: &str) -> Option<usize> {
        let name = if name.is_empty() { "default" } else { name };
        self.kinds.iter().position(|k| k.name == name).or((self.kinds.len() == 1 && name == "default").then_some(0))
    }

    /// A kind's filter: area costs, and the areas it never enters left out.
    pub fn filter(&self, kind: usize) -> super::detour::Filter {
        let mut costs = [1.0f32; 16];
        let mut include: u16 = 0xffff;
        for (i, (name, cost)) in self.areas.iter().enumerate() {
            costs[i + 1] = *cost;
            if self.kinds[kind].avoid.contains(name) {
                include &= !(1u16 << (i + 1));
            }
        }
        super::detour::Filter { costs, include }
    }

    /// The game's point in Recast's space (2D: the XY plane is Recast's XZ).
    pub fn to_recast(&self, p: Vec3) -> Vec3 {
        if self.two_d { Vec3::new(p.x, 0.0, p.y) } else { p }
    }

    pub fn from_recast(&self, p: Vec3, z: f32) -> Vec3 {
        if self.two_d { Vec3::new(p.x, p.z, z) } else { p }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_navigation_settings() {
        let t: toml::Table = "cell = 0.25\n[agents.default]\nradius = 0.5\navoid = [\"water\"]\n[agents.big]\nradius = 1.2\nheight = 3\n[areas]\nwater = 4\nmud = 2".parse().unwrap();
        let c = NavConfig::from_table(&t, false).unwrap();
        assert_eq!(c.kinds.len(), 2);
        let water = c.area("water").unwrap() as usize;
        assert!(c.area("mud").is_some() && water > 0);
        let f = c.filter(c.kind("default").unwrap());
        assert_eq!(f.costs[water], 4.0);
        assert_eq!(f.include & (1 << water), 0, "default agents never enter water");
        assert_ne!(c.filter(c.kind("big").unwrap()).include & (1 << water), 0);
        let error = |s: &str| NavConfig::from_table(&s.parse().unwrap(), false).unwrap_err();
        assert!(error("cel = 1").contains("has no `cel`"));
        assert!(error("[agents.a]\navoid = [\"lava\"]").contains("isn't one of"));
        let two = NavConfig::from_table(&toml::Table::new(), true).unwrap();
        assert!(two.two_d && two.kinds[0].radius == 16.0);
        assert_eq!(two.to_recast(Vec3::new(3.0, 4.0, 0.0)), Vec3::new(3.0, 0.0, 4.0));
    }
}
