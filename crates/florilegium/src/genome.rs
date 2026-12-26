use crate::*;

// ---------------------------------------------------------------- genome

/// Fifteen body plans. A plan keeps botany's rules: a lily has its
/// parts in threes, a pea flower is two-sided with a pod.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BodyPlan {
    Rose,
    Lily,
    Pea,
    Umbellifer,
    Mustard,
    Daisy,
    Bell,
    Orchid,
    Iris,
    Poppy,
    Heath,
    Vine,
    Grass,
    Thistle,
    Foxglove,
}

impl BodyPlan {
    pub const ALL: [Self; 15] = [
        Self::Rose,
        Self::Lily,
        Self::Pea,
        Self::Umbellifer,
        Self::Mustard,
        Self::Daisy,
        Self::Bell,
        Self::Orchid,
        Self::Iris,
        Self::Poppy,
        Self::Heath,
        Self::Vine,
        Self::Grass,
        Self::Thistle,
        Self::Foxglove,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Rose => "rose",
            Self::Lily => "lily",
            Self::Pea => "pea",
            Self::Umbellifer => "umbellifer",
            Self::Mustard => "mustard",
            Self::Daisy => "daisy",
            Self::Bell => "bellflower",
            Self::Orchid => "orchid",
            Self::Iris => "iris",
            Self::Poppy => "poppy",
            Self::Heath => "heath",
            Self::Vine => "vine",
            Self::Grass => "grass",
            Self::Thistle => "thistle",
            Self::Foxglove => "foxglove",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlowerForm {
    Wheel,
    Cup,
    Bell,
    Pea,
    Lily,
    Rose,
    Umbel,
    Spike,
    Composite,
    Tube,
    Star,
    Orchid,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeafShape {
    Oval,
    Lance,
    Round,
    Heart,
    Lobed,
    Needle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fruit {
    Berries,
    Pod,
    Nutlets,
    Hip,
    Capsule,
    SeedHead,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VisitorKind {
    Butterfly,
    Moth,
    Bee,
    Hoverfly,
    Dragonfly,
    Ladybird,
    Beetle,
    Caterpillar,
    Snail,
    Bird,
    Hummingbird,
    Hawkmoth,
    Damselfly,
    Bumblebee,
    SolitaryBee,
}

impl VisitorKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Butterfly => "butterfly",
            Self::Moth => "moth",
            Self::Bee => "bee",
            Self::Hoverfly => "hoverfly",
            Self::Dragonfly => "dragonfly",
            Self::Ladybird => "ladybird",
            Self::Beetle => "beetle",
            Self::Caterpillar => "caterpillar",
            Self::Snail => "snail",
            Self::Bird => "bird",
            Self::Hummingbird => "hummingbird",
            Self::Hawkmoth => "hawkmoth",
            Self::Damselfly => "damselfly",
            Self::Bumblebee => "bumblebee",
            Self::SolitaryBee => "solitarybee",
        }
    }
}

/// A species: 61-trait genome sampled in upstream order, plus the
/// derived fields the painter reads.
#[derive(Clone, Debug, PartialEq)]
pub struct Species {
    pub plan: BodyPlan,
    pub form: FlowerForm,
    pub petals: usize,
    pub petal_len: f32,
    pub petal_width: f32,
    pub petal_notch: bool,
    pub centre_r: f32,
    pub stamens: usize,
    pub cluster: usize,
    pub leaf: LeafShape,
    pub leaflets: usize,
    pub leaf_len: f32,
    pub leaf_width: f32,
    pub serrated: bool,
    pub hairy: bool,
    pub tendrils: bool,
    pub thorns: bool,
    pub stem_curve: f32,
    pub branch_angle: f32,
    pub fruit: Fruit,
    pub visitor: VisitorKind,
    /// 0 = ink hue, 1 = fully natural colour.
    pub naturalness: f32,
    pub hue_shift: f32,
    pub genome: Vec<(&'static str, TraitValue)>,
}

impl Species {
    pub fn sample(rng: &mut Rng) -> Self {
        let plan = *rng.pick(&BodyPlan::ALL);
        Self::sample_plan(rng, plan)
    }

    pub fn sample_plan(rng: &mut Rng, plan: BodyPlan) -> Self {
        use BodyPlan as B;
        use FlowerForm as F;
        let (form, petals, leaf, fruit, visitor) = match plan {
            B::Rose => (F::Rose, 5, LeafShape::Oval, Fruit::Hip, VisitorKind::Bee),
            B::Lily => (
                F::Lily,
                6,
                LeafShape::Lance,
                Fruit::Capsule,
                VisitorKind::Hawkmoth,
            ),
            B::Pea => (F::Pea, 5, LeafShape::Oval, Fruit::Pod, VisitorKind::Bee),
            B::Umbellifer => (
                F::Umbel,
                5,
                LeafShape::Lobed,
                Fruit::SeedHead,
                VisitorKind::Hoverfly,
            ),
            B::Mustard => (F::Wheel, 4, LeafShape::Oval, Fruit::Pod, VisitorKind::Bee),
            B::Daisy => (
                F::Composite,
                13,
                LeafShape::Lance,
                Fruit::SeedHead,
                VisitorKind::Butterfly,
            ),
            B::Bell => (
                F::Bell,
                5,
                LeafShape::Heart,
                Fruit::Capsule,
                VisitorKind::Bee,
            ),
            B::Orchid => (
                F::Orchid,
                6,
                LeafShape::Oval,
                Fruit::Capsule,
                VisitorKind::Moth,
            ),
            B::Iris => (
                F::Lily,
                6,
                LeafShape::Needle,
                Fruit::Capsule,
                VisitorKind::Bee,
            ),
            B::Poppy => (
                F::Cup,
                4,
                LeafShape::Lobed,
                Fruit::Capsule,
                VisitorKind::Beetle,
            ),
            B::Heath => (
                F::Bell,
                4,
                LeafShape::Needle,
                Fruit::Berries,
                VisitorKind::Bee,
            ),
            B::Vine => (
                F::Star,
                5,
                LeafShape::Heart,
                Fruit::Berries,
                VisitorKind::Bird,
            ),
            B::Grass => (
                F::Spike,
                3,
                LeafShape::Needle,
                Fruit::SeedHead,
                VisitorKind::Caterpillar,
            ),
            B::Thistle => (
                F::Composite,
                21,
                LeafShape::Lobed,
                Fruit::SeedHead,
                VisitorKind::Butterfly,
            ),
            B::Foxglove => (
                F::Tube,
                5,
                LeafShape::Oval,
                Fruit::Capsule,
                VisitorKind::Bee,
            ),
        };
        let mut genome = sample_genome(rng);
        // The registry samples choices uniform; upstream weights
        // compound leaves / rosettes / dissection much rarer.
        // Normalise here so drawing traits stay botanical.
        let compound_plan = matches!(plan, B::Rose | B::Pea | B::Umbellifer);
        for (name, v) in genome.iter_mut() {
            match (*name, &mut *v) {
                ("compound", TraitValue::Choice(c))
                    if *c != "simple" && !compound_plan && rng.chance(0.78) =>
                {
                    *c = "simple";
                }
                ("hairy", TraitValue::Int(h)) if *h == 1 && rng.chance(0.7) => {
                    *h = 0;
                }
                ("arrangement", TraitValue::Choice(c))
                    if matches!(*c, "rosette" | "crown") && rng.chance(0.65) =>
                {
                    *c = "alternate";
                }
                _ => {}
            }
        }
        let margin = genome
            .iter()
            .find(|(n, _)| *n == "leafmargin")
            .map(|(_, v)| v.clone());
        if !matches!(
            margin,
            Some(TraitValue::Choice("lobed" | "pinnatifid" | "palmatelobed"))
        ) {
            for (name, v) in genome.iter_mut() {
                if *name == "dissection" {
                    if let TraitValue::Num(d) = v {
                        *d = d.min(0.2);
                    }
                }
            }
        }
        // Derived fields come from the genome traits (clamped: the
        // registry samples uniform ranges, plan rules below win).
        // Before this, petal_width/petal_notch/centre_r/branch_angle/
        // naturalness and the whole genome vector drove nothing.
        let g = |name: &str| {
            genome
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, v)| v.clone())
        };
        let num = |name: &str, d: f32| match g(name) {
            Some(TraitValue::Num(v)) => v,
            _ => d,
        };
        let int = |name: &str, d: i32| match g(name) {
            Some(TraitValue::Int(v)) => v,
            _ => d,
        };
        let choice = |name: &str| match g(name) {
            Some(TraitValue::Choice(v)) => v,
            _ => "",
        };
        let color = choice("color");
        let leaf = match choice("leafshape") {
            "linear" => LeafShape::Needle,
            "lanceolate" | "oblong" => LeafShape::Lance,
            "orbicular" | "reniform" => LeafShape::Round,
            "cordate" => LeafShape::Heart,
            _ if matches!(plan, B::Umbellifer | B::Poppy | B::Thistle) => LeafShape::Lobed,
            _ => leaf,
        };
        let fruit = if plan == B::Pea {
            Fruit::Pod
        } else {
            match choice("fruit") {
                "berry" | "drupe" | "pome" => Fruit::Berries,
                "legume" | "silique" | "silicle" | "follicle" => Fruit::Pod,
                "nutlets" | "nut" | "samara" | "schizocarp" | "achene" => Fruit::Nutlets,
                "hip" => Fruit::Hip,
                "pappus" | "spores" => Fruit::SeedHead,
                _ => fruit,
            }
        };
        let petals = match plan {
            B::Daisy | B::Thistle => int("merosity", 13).clamp(8, 21) as usize,
            _ => petals + usize::from(int("merovar", 0) == 1 && matches!(plan, B::Rose | B::Vine)),
        };
        Self {
            genome: genome.clone(),
            plan,
            form,
            petals,
            // size = flower diameter mm (upstream fd: illustrator scale)
            petal_len: (0.72 + 0.55 * (num("size", 45.0) / 90.0)).clamp(0.72, 1.27),
            // petalaspect = length / full width; W = half-width fraction
            petal_width: (0.5 / num("petalaspect", 1.6).max(0.5)).clamp(0.08, 0.48),
            petal_notch: matches!(choice("apex"), "emarginate" | "bifid" | "fringed"),
            centre_r: match choice("guides") {
                "eye" => 0.20,
                "blotch" => 0.16,
                "dots" => 0.14,
                _ => 0.12,
            } + match choice("corona") {
                "trumpet" => 0.10,
                "cup" => 0.06,
                _ => 0.0,
            },
            stamens: match choice("stamens") {
                "exserted" => 6 + rng.usize(6),
                "none" => 0,
                _ => 3 + rng.usize(4),
            },
            cluster: (1 + (int("count", 8).max(0) / 6) as usize).clamp(1, 12),
            leaf,
            leaflets: match choice("compound") {
                "simple" => 1,
                "trifoliate" => 3,
                _ => int("leaflets", 5).clamp(3, 9) as usize,
            },
            leaf_len: (0.78 + num("leafaspect", 2.5) / 22.0).clamp(0.78, 1.45),
            // leafaspect = length / full width -> max half-width fraction
            leaf_width: (0.5 / num("leafaspect", 2.5).max(0.5)).clamp(0.05, 0.42),
            serrated: matches!(
                choice("leafmargin"),
                "serrate"
                    | "doubly"
                    | "dentate"
                    | "crenate"
                    | "lobed"
                    | "pinnatifid"
                    | "palmatelobed"
            ),
            hairy: int("hairy", 0) == 1,
            tendrils: plan == B::Pea || plan == B::Vine || int("tendrils", 0) == 1,
            thorns: plan == B::Rose || plan == B::Thistle || choice("section") == "prickly",
            stem_curve: (0.32
                + num("curl", 0.1)
                + if choice("habit") == "climbing" {
                    0.22
                } else {
                    0.0
                })
            .clamp(0.06, 0.85),
            branch_angle: (match choice("arrangement") {
                "opposite" => 0.92,
                "whorled" => 1.02,
                "rosette" | "crown" => 1.12,
                "distichous" => 0.68,
                _ => 0.58,
            } + num("twist", 0.0) / 220.0)
                .clamp(0.45, 1.25),
            fruit,
            visitor,
            naturalness: match color {
                "white" => 0.30,
                "yellow" | "orange" | "red" => 0.35,
                "pink" | "violet" => 0.20,
                _ => 0.05,
            },
            // Delft stays blue; colour trait shifts tone (white = pale)
            hue_shift: match color {
                "white" => 0.20,
                "yellow" => 0.10,
                "pink" => 0.05,
                "violet" => -0.06,
                "red" | "orange" => -0.03,
                _ => 0.0,
            } + rng.range(-0.03, 0.03),
        }
    }

    /// Genome trait accessors: drawing reads traits through these.
    pub fn trait_choice(&self, name: &str) -> &'static str {
        match self.genome.iter().find(|(n, _)| *n == name) {
            Some((_, TraitValue::Choice(v))) => v,
            _ => "",
        }
    }
    pub fn trait_num(&self, name: &str, default: f32) -> f32 {
        match self.genome.iter().find(|(n, _)| *n == name) {
            Some((_, TraitValue::Num(v))) => *v,
            _ => default,
        }
    }
    pub fn trait_int(&self, name: &str, default: i32) -> i32 {
        match self.genome.iter().find(|(n, _)| *n == name) {
            Some((_, TraitValue::Int(v))) => *v,
            _ => default,
        }
    }

    /// The species can describe itself, as upstream's do.
    pub fn describe(&self) -> String {
        let form = match self.form {
            FlowerForm::Wheel => "wheel",
            FlowerForm::Cup => "cup",
            FlowerForm::Bell => "bell",
            FlowerForm::Pea => "pea flower",
            FlowerForm::Lily => "lily",
            FlowerForm::Rose => "rose",
            FlowerForm::Umbel => "umbel",
            FlowerForm::Spike => "spike",
            FlowerForm::Composite => "composite head",
            FlowerForm::Tube => "tube",
            FlowerForm::Star => "star",
            FlowerForm::Orchid => "orchid",
        };
        let leaf = match self.leaf {
            LeafShape::Oval => "oval",
            LeafShape::Lance => "lance-shaped",
            LeafShape::Round => "round",
            LeafShape::Heart => "heart-shaped",
            LeafShape::Lobed => "lobed",
            LeafShape::Needle => "needle",
        };
        let fruit = match self.fruit {
            Fruit::Berries => "berries",
            Fruit::Pod => "pods",
            Fruit::Nutlets => "nutlets",
            Fruit::Hip => "hips",
            Fruit::Capsule => "capsules",
            Fruit::SeedHead => "seed heads",
        };
        format!(
            "A {} of {} petals, for {}s; {}{} {} leaves{}; then {}.",
            form,
            self.petals,
            self.visitor.label(),
            if self.hairy { "hairy, " } else { "" },
            if self.serrated {
                "serrated"
            } else {
                "smooth-edged"
            },
            leaf,
            if self.tendrils {
                ", climbing by tendrils"
            } else {
                ""
            },
            fruit
        )
    }
}

/// The document's eight species, sampled once from the seed.
pub fn species(seed: u64) -> Vec<Species> {
    let mut rng = Rng::new(mix(seed, 0x5eed));
    (0..8).map(|_| Species::sample(&mut rng)).collect()
}

// ---------------------------------------------------------- trait registry
/// The 61 tabled species traits, in upstream draw order
/// (`florilegium-species.lua`, docs/traits.md). Data-driven:
/// adding a trait = one row here; sampling/validation follow.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TraitKind {
    Choice(&'static [&'static str]),
    Int(i32, i32),
    Num(f32, f32),
}
#[derive(Clone, Copy, Debug)]
pub struct TraitDef {
    pub name: &'static str,
    pub kind: TraitKind,
}
#[derive(Clone, Debug, PartialEq)]
pub enum TraitValue {
    Choice(&'static str),
    Int(i32),
    Num(f32),
}
pub const SPECIES_TRAITS: &[TraitDef] = &[
    TraitDef {
        name: "plan",
        kind: TraitKind::Choice(&[
            "borage",
            "catkin",
            "columbine",
            "daisy",
            "eudicot",
            "fern",
            "heath",
            "iris",
            "lily",
            "mint",
            "monocot",
            "mustard",
            "pea",
            "rose",
            "umbellifer",
        ]),
    },
    TraitDef {
        name: "syndrome",
        kind: TraitKind::Choice(&[
            "bee",
            "beetle",
            "bird",
            "butterfly",
            "fly",
            "moth",
            "none",
            "wind",
        ]),
    },
    TraitDef {
        name: "color",
        kind: TraitKind::Choice(&[
            "blue", "green", "orange", "pink", "red", "violet", "white", "yellow",
        ]),
    },
    TraitDef {
        name: "form",
        kind: TraitKind::Choice(&[
            "bilabiate",
            "campanulate",
            "cruciform",
            "funnelform",
            "head",
            "iris",
            "lily",
            "none",
            "orchid",
            "papilionaceous",
            "rosaceous",
            "rotate",
            "salverform",
            "spurred",
            "tubular",
            "urceolate",
        ]),
    },
    TraitDef {
        name: "symmetry",
        kind: TraitKind::Choice(&["bilateral", "none", "radial"]),
    },
    TraitDef {
        name: "fused",
        kind: TraitKind::Int(0, 1),
    },
    TraitDef {
        name: "merosity",
        kind: TraitKind::Int(0, 21),
    },
    TraitDef {
        name: "merovar",
        kind: TraitKind::Int(0, 1),
    },
    TraitDef {
        name: "petalshape",
        kind: TraitKind::Choice(&[
            "lanceolate",
            "linear",
            "none",
            "oblong",
            "obovate",
            "orbicular",
            "spatulate",
        ]),
    },
    TraitDef {
        name: "petalaspect",
        kind: TraitKind::Num(0.9, 6.0),
    },
    TraitDef {
        name: "apex",
        kind: TraitKind::Choice(&[
            "acuminate",
            "acute",
            "bifid",
            "emarginate",
            "fringed",
            "none",
            "rounded",
        ]),
    },
    TraitDef {
        name: "petalmargin",
        kind: TraitKind::Choice(&[
            "crenate",
            "entire",
            "fimbriate",
            "laciniate",
            "none",
            "undulate",
        ]),
    },
    TraitDef {
        name: "petalamp",
        kind: TraitKind::Num(0.0, 0.06),
    },
    TraitDef {
        name: "claw",
        kind: TraitKind::Num(0.0, 0.5),
    },
    TraitDef {
        name: "reflex",
        kind: TraitKind::Num(-80.0, 30.0),
    },
    TraitDef {
        name: "overlap",
        kind: TraitKind::Num(0.0, 0.4),
    },
    TraitDef {
        name: "cup",
        kind: TraitKind::Num(0.0, 1.0),
    },
    TraitDef {
        name: "guides",
        kind: TraitKind::Choice(&["blotch", "dots", "eye", "lines", "none"]),
    },
    TraitDef {
        name: "guidecount",
        kind: TraitKind::Int(0, 6),
    },
    TraitDef {
        name: "picotee",
        kind: TraitKind::Int(0, 1),
    },
    TraitDef {
        name: "corona",
        kind: TraitKind::Choice(&["cup", "none", "trumpet"]),
    },
    TraitDef {
        name: "spurs",
        kind: TraitKind::Choice(&["all", "none"]),
    },
    TraitDef {
        name: "stamens",
        kind: TraitKind::Choice(&["exserted", "included", "none"]),
    },
    TraitDef {
        name: "orient",
        kind: TraitKind::Choice(&["erect", "horizontal", "nodding"]),
    },
    TraitDef {
        name: "inflo",
        kind: TraitKind::Choice(&[
            "catkin",
            "corymb",
            "cumbel",
            "dichasium",
            "head",
            "monochasium",
            "none",
            "panicle",
            "raceme",
            "solitary",
            "spike",
            "thyrse",
            "umbel",
        ]),
    },
    TraitDef {
        name: "count",
        kind: TraitKind::Int(0, 80),
    },
    TraitDef {
        name: "rays",
        kind: TraitKind::Int(0, 20),
    },
    TraitDef {
        name: "depth",
        kind: TraitKind::Int(0, 3),
    },
    TraitDef {
        name: "openorder",
        kind: TraitKind::Choice(&["base", "center", "none", "outside"]),
    },
    TraitDef {
        name: "siderule",
        kind: TraitKind::Choice(&["alternate", "none", "same"]),
    },
    TraitDef {
        name: "coil",
        kind: TraitKind::Num(0.0, 1.0),
    },
    TraitDef {
        name: "size",
        kind: TraitKind::Num(0.0, 90.0),
    },
    TraitDef {
        name: "compound",
        kind: TraitKind::Choice(&[
            "bipinnate",
            "frond",
            "palmate",
            "pinnate",
            "simple",
            "trifoliate",
        ]),
    },
    TraitDef {
        name: "leaflets",
        kind: TraitKind::Int(0, 9),
    },
    TraitDef {
        name: "leafshape",
        kind: TraitKind::Choice(&[
            "cordate",
            "deltoid",
            "elliptic",
            "hastate",
            "lanceolate",
            "linear",
            "oblong",
            "obovate",
            "orbicular",
            "ovate",
            "reniform",
            "sagittate",
        ]),
    },
    TraitDef {
        name: "leafaspect",
        kind: TraitKind::Num(0.6, 20.0),
    },
    TraitDef {
        name: "leafmargin",
        kind: TraitKind::Choice(&[
            "crenate",
            "dentate",
            "doubly",
            "entire",
            "lobed",
            "palmatelobed",
            "pinnatifid",
            "serrate",
            "undulate",
        ]),
    },
    TraitDef {
        name: "teeth",
        kind: TraitKind::Int(0, 28),
    },
    TraitDef {
        name: "dissection",
        kind: TraitKind::Num(0.0, 0.92),
    },
    TraitDef {
        name: "leafapex",
        kind: TraitKind::Choice(&[
            "acuminate",
            "acute",
            "emarginate",
            "mucronate",
            "obtuse",
            "rounded",
        ]),
    },
    TraitDef {
        name: "leafbase",
        kind: TraitKind::Choice(&[
            "auriculate",
            "cordate",
            "cuneate",
            "oblique",
            "rounded",
            "truncate",
        ]),
    },
    TraitDef {
        name: "venation",
        kind: TraitKind::Choice(&["arcuate", "forked", "palmate", "parallel", "pinnate"]),
    },
    TraitDef {
        name: "attachment",
        kind: TraitKind::Choice(&["clasping", "none", "petiolate", "sessile", "sheathing"]),
    },
    TraitDef {
        name: "stipules",
        kind: TraitKind::Choice(&["leafy", "none", "small"]),
    },
    TraitDef {
        name: "arrangement",
        kind: TraitKind::Choice(&[
            "alternate",
            "crown",
            "distichous",
            "opposite",
            "rosette",
            "whorled",
        ]),
    },
    TraitDef {
        name: "curl",
        kind: TraitKind::Num(-0.3, 0.6),
    },
    TraitDef {
        name: "twist",
        kind: TraitKind::Num(0.0, 50.0),
    },
    TraitDef {
        name: "taper",
        kind: TraitKind::Num(0.4, 1.0),
    },
    TraitDef {
        name: "turns",
        kind: TraitKind::Int(0, 1),
    },
    TraitDef {
        name: "habit",
        kind: TraitKind::Choice(&["climbing", "erect", "sprawling", "woody"]),
    },
    TraitDef {
        name: "section",
        kind: TraitKind::Choice(&["prickly", "ribbed", "round", "square"]),
    },
    TraitDef {
        name: "hairy",
        kind: TraitKind::Int(0, 1),
    },
    TraitDef {
        name: "tendrils",
        kind: TraitKind::Int(0, 1),
    },
    TraitDef {
        name: "fruit",
        kind: TraitKind::Choice(&[
            "achene",
            "berry",
            "capsule",
            "drupe",
            "follicle",
            "hip",
            "legume",
            "nut",
            "nutlets",
            "pappus",
            "pome",
            "samara",
            "schizocarp",
            "silicle",
            "silique",
            "spores",
        ]),
    },
    TraitDef {
        name: "phenology",
        kind: TraitKind::Num(-0.15, 0.15),
    },
    TraitDef {
        name: "division",
        kind: TraitKind::Int(0, 3),
    },
    TraitDef {
        name: "pinnae",
        kind: TraitKind::Int(0, 26),
    },
    TraitDef {
        name: "outline",
        kind: TraitKind::Choice(&["deltoid", "lanceolate", "none", "oblong", "ovate"]),
    },
    TraitDef {
        name: "stipe",
        kind: TraitKind::Num(0.0, 0.4),
    },
    TraitDef {
        name: "sori",
        kind: TraitKind::Choice(&["dots", "lines", "marginal", "none"]),
    },
    TraitDef {
        name: "dimorphic",
        kind: TraitKind::Int(0, 1),
    },
];

impl TraitDef {
    pub fn sample(&self, rng: &mut Rng) -> TraitValue {
        match self.kind {
            TraitKind::Choice(xs) => TraitValue::Choice(rng.pick(xs)),
            TraitKind::Int(lo, hi) => TraitValue::Int(rng.int(lo, hi)),
            TraitKind::Num(lo, hi) => TraitValue::Num(rng.range(lo, hi)),
        }
    }
}

/// Sample the full 61-trait genome in upstream order.
pub fn sample_genome(rng: &mut Rng) -> Vec<(&'static str, TraitValue)> {
    SPECIES_TRAITS
        .iter()
        .map(|t| (t.name, t.sample(rng)))
        .collect()
}
