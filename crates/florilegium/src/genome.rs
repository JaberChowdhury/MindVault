use crate::*;
use std::f32::consts::{PI, TAU};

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
            B::Lily => (F::Lily, 6, LeafShape::Lance, Fruit::Capsule, VisitorKind::Hawkmoth),
            B::Pea => (F::Pea, 5, LeafShape::Oval, Fruit::Pod, VisitorKind::Bee),
            B::Umbellifer => (F::Umbel, 5, LeafShape::Lobed, Fruit::SeedHead, VisitorKind::Hoverfly),
            B::Mustard => (F::Wheel, 4, LeafShape::Oval, Fruit::Pod, VisitorKind::Bee),
            B::Daisy => (F::Composite, 13, LeafShape::Lance, Fruit::SeedHead, VisitorKind::Butterfly),
            B::Bell => (F::Bell, 5, LeafShape::Heart, Fruit::Capsule, VisitorKind::Bee),
            B::Orchid => (F::Orchid, 6, LeafShape::Oval, Fruit::Capsule, VisitorKind::Moth),
            B::Iris => (F::Lily, 6, LeafShape::Needle, Fruit::Capsule, VisitorKind::Bee),
            B::Poppy => (F::Cup, 4, LeafShape::Lobed, Fruit::Capsule, VisitorKind::Beetle),
            B::Heath => (F::Bell, 4, LeafShape::Needle, Fruit::Berries, VisitorKind::Bee),
            B::Vine => (F::Star, 5, LeafShape::Heart, Fruit::Berries, VisitorKind::Bird),
            B::Grass => (F::Spike, 3, LeafShape::Needle, Fruit::SeedHead, VisitorKind::Caterpillar),
            B::Thistle => (F::Composite, 21, LeafShape::Lobed, Fruit::SeedHead, VisitorKind::Butterfly),
            B::Foxglove => (F::Tube, 5, LeafShape::Oval, Fruit::Capsule, VisitorKind::Bee),
        };
        let genome = sample_genome(rng);
        Self {
            genome,
            plan,
            form,
            petals,
            petal_len: rng.range(0.75, 1.3),
            petal_width: rng.range(0.3, 0.62),
            petal_notch: rng.chance(0.35),
            centre_r: rng.range(0.14, 0.3),
            stamens: 3 + rng.usize(9),
            cluster: 1 + rng.usize(7),
            leaf,
            leaflets: match plan {
                B::Rose | B::Pea => 3 + 2 * rng.usize(3),
                B::Umbellifer => 5 + rng.usize(6),
                _ => 1,
            },
            leaf_len: rng.range(0.8, 1.5),
            leaf_width: rng.range(0.22, 0.5),
            serrated: rng.chance(0.4),
            hairy: rng.chance(0.3),
            tendrils: plan == B::Pea || plan == B::Vine || rng.chance(0.15),
            thorns: plan == B::Rose || plan == B::Thistle,
            stem_curve: rng.range(0.15, 0.6),
            branch_angle: rng.range(0.45, 0.95),
            fruit,
            visitor,
            naturalness: rng.range(0.0, 0.35),
            hue_shift: rng.range(-0.12, 0.12),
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
            if self.serrated { "serrated" } else { "smooth-edged" },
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
pub enum TraitKind { Choice(&'static [&'static str]), Int(i32, i32), Num(f32, f32) }
#[derive(Clone, Copy, Debug)]
pub struct TraitDef { pub name: &'static str, pub kind: TraitKind }
#[derive(Clone, Debug, PartialEq)]
pub enum TraitValue { Choice(&'static str), Int(i32), Num(f32) }
pub const SPECIES_TRAITS: &[TraitDef] = &[
    TraitDef { name: "plan", kind: TraitKind::Choice(&["borage", "catkin", "columbine", "daisy", "eudicot", "fern", "heath", "iris", "lily", "mint", "monocot", "mustard", "pea", "rose", "umbellifer"]) },
    TraitDef { name: "syndrome", kind: TraitKind::Choice(&["bee", "beetle", "bird", "butterfly", "fly", "moth", "none", "wind"]) },
    TraitDef { name: "color", kind: TraitKind::Choice(&["blue", "green", "orange", "pink", "red", "violet", "white", "yellow"]) },
    TraitDef { name: "form", kind: TraitKind::Choice(&["bilabiate", "campanulate", "cruciform", "funnelform", "head", "iris", "lily", "none", "orchid", "papilionaceous", "rosaceous", "rotate", "salverform", "spurred", "tubular", "urceolate"]) },
    TraitDef { name: "symmetry", kind: TraitKind::Choice(&["bilateral", "none", "radial"]) },
    TraitDef { name: "fused", kind: TraitKind::Int(0, 1) },
    TraitDef { name: "merosity", kind: TraitKind::Int(0, 21) },
    TraitDef { name: "merovar", kind: TraitKind::Int(0, 1) },
    TraitDef { name: "petalshape", kind: TraitKind::Choice(&["lanceolate", "linear", "none", "oblong", "obovate", "orbicular", "spatulate"]) },
    TraitDef { name: "petalaspect", kind: TraitKind::Num(0.9, 6.0) },
    TraitDef { name: "apex", kind: TraitKind::Choice(&["acuminate", "acute", "bifid", "emarginate", "fringed", "none", "rounded"]) },
    TraitDef { name: "petalmargin", kind: TraitKind::Choice(&["crenate", "entire", "fimbriate", "laciniate", "none", "undulate"]) },
    TraitDef { name: "petalamp", kind: TraitKind::Num(0.0, 0.06) },
    TraitDef { name: "claw", kind: TraitKind::Num(0.0, 0.5) },
    TraitDef { name: "reflex", kind: TraitKind::Num(-80.0, 30.0) },
    TraitDef { name: "overlap", kind: TraitKind::Num(0.0, 0.4) },
    TraitDef { name: "cup", kind: TraitKind::Num(0.0, 1.0) },
    TraitDef { name: "guides", kind: TraitKind::Choice(&["blotch", "dots", "eye", "lines", "none"]) },
    TraitDef { name: "guidecount", kind: TraitKind::Int(0, 6) },
    TraitDef { name: "picotee", kind: TraitKind::Int(0, 1) },
    TraitDef { name: "corona", kind: TraitKind::Choice(&["cup", "none", "trumpet"]) },
    TraitDef { name: "spurs", kind: TraitKind::Choice(&["all", "none"]) },
    TraitDef { name: "stamens", kind: TraitKind::Choice(&["exserted", "included", "none"]) },
    TraitDef { name: "orient", kind: TraitKind::Choice(&["erect", "horizontal", "nodding"]) },
    TraitDef { name: "inflo", kind: TraitKind::Choice(&["catkin", "corymb", "cumbel", "dichasium", "head", "monochasium", "none", "panicle", "raceme", "solitary", "spike", "thyrse", "umbel"]) },
    TraitDef { name: "count", kind: TraitKind::Int(0, 80) },
    TraitDef { name: "rays", kind: TraitKind::Int(0, 20) },
    TraitDef { name: "depth", kind: TraitKind::Int(0, 3) },
    TraitDef { name: "openorder", kind: TraitKind::Choice(&["base", "center", "none", "outside"]) },
    TraitDef { name: "siderule", kind: TraitKind::Choice(&["alternate", "none", "same"]) },
    TraitDef { name: "coil", kind: TraitKind::Num(0.0, 1.0) },
    TraitDef { name: "size", kind: TraitKind::Num(0.0, 90.0) },
    TraitDef { name: "compound", kind: TraitKind::Choice(&["bipinnate", "frond", "palmate", "pinnate", "simple", "trifoliate"]) },
    TraitDef { name: "leaflets", kind: TraitKind::Int(0, 9) },
    TraitDef { name: "leafshape", kind: TraitKind::Choice(&["cordate", "deltoid", "elliptic", "hastate", "lanceolate", "linear", "oblong", "obovate", "orbicular", "ovate", "reniform", "sagittate"]) },
    TraitDef { name: "leafaspect", kind: TraitKind::Num(0.6, 20.0) },
    TraitDef { name: "leafmargin", kind: TraitKind::Choice(&["crenate", "dentate", "doubly", "entire", "lobed", "palmatelobed", "pinnatifid", "serrate", "undulate"]) },
    TraitDef { name: "teeth", kind: TraitKind::Int(0, 28) },
    TraitDef { name: "dissection", kind: TraitKind::Num(0.0, 0.92) },
    TraitDef { name: "leafapex", kind: TraitKind::Choice(&["acuminate", "acute", "emarginate", "mucronate", "obtuse", "rounded"]) },
    TraitDef { name: "leafbase", kind: TraitKind::Choice(&["auriculate", "cordate", "cuneate", "oblique", "rounded", "truncate"]) },
    TraitDef { name: "venation", kind: TraitKind::Choice(&["arcuate", "forked", "palmate", "parallel", "pinnate"]) },
    TraitDef { name: "attachment", kind: TraitKind::Choice(&["clasping", "none", "petiolate", "sessile", "sheathing"]) },
    TraitDef { name: "stipules", kind: TraitKind::Choice(&["leafy", "none", "small"]) },
    TraitDef { name: "arrangement", kind: TraitKind::Choice(&["alternate", "crown", "distichous", "opposite", "rosette", "whorled"]) },
    TraitDef { name: "curl", kind: TraitKind::Num(-0.3, 0.6) },
    TraitDef { name: "twist", kind: TraitKind::Num(0.0, 50.0) },
    TraitDef { name: "taper", kind: TraitKind::Num(0.4, 1.0) },
    TraitDef { name: "turns", kind: TraitKind::Int(0, 1) },
    TraitDef { name: "habit", kind: TraitKind::Choice(&["climbing", "erect", "sprawling", "woody"]) },
    TraitDef { name: "section", kind: TraitKind::Choice(&["prickly", "ribbed", "round", "square"]) },
    TraitDef { name: "hairy", kind: TraitKind::Int(0, 1) },
    TraitDef { name: "tendrils", kind: TraitKind::Int(0, 1) },
    TraitDef { name: "fruit", kind: TraitKind::Choice(&["achene", "berry", "capsule", "drupe", "follicle", "hip", "legume", "nut", "nutlets", "pappus", "pome", "samara", "schizocarp", "silicle", "silique", "spores"]) },
    TraitDef { name: "phenology", kind: TraitKind::Num(-0.15, 0.15) },
    TraitDef { name: "division", kind: TraitKind::Int(0, 3) },
    TraitDef { name: "pinnae", kind: TraitKind::Int(0, 26) },
    TraitDef { name: "outline", kind: TraitKind::Choice(&["deltoid", "lanceolate", "none", "oblong", "ovate"]) },
    TraitDef { name: "stipe", kind: TraitKind::Num(0.0, 0.4) },
    TraitDef { name: "sori", kind: TraitKind::Choice(&["dots", "lines", "marginal", "none"]) },
    TraitDef { name: "dimorphic", kind: TraitKind::Int(0, 1) },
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
    SPECIES_TRAITS.iter().map(|t| (t.name, t.sample(rng))).collect()
}

