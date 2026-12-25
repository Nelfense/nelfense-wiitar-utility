//! Remote generations, colors and history. Bluetooth doesn't report the color: the user picks it once and it is remembered by address.
use crate::lang::t;
use std::collections::BTreeMap;

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum Gen {
    /// The original (0306). Still the same remote if a MotionPlus is added later.
    Original,
    /// First Wii Remote Plus (0306, MotionPlus inside)
    EarlyPlus,
    /// Newer Wii Remote Plus (0330, RVL-CNT-01-TR)
    Plus,
}

pub const GENS: [Gen; 3] = [Gen::Original, Gen::EarlyPlus, Gen::Plus];

impl Gen {
    pub fn name(self) -> &'static str {
        match self {
            Gen::Original => t("Original Wii Remote", "İlk Wii Remote"),
            Gen::EarlyPlus => t("Wii Remote Plus, first version", "Wii Remote Plus, ilk sürüm"),
            Gen::Plus => t("Wii Remote Plus, newer version (-TR)", "Wii Remote Plus, yeni sürüm (-TR)"),
        }
    }
    pub fn about(self) -> &'static str {
        match self {
            Gen::Original => t("2006 to 2010. No “Wii MotionPlus INSIDE” text under the Wii logo. Adding a MotionPlus adapter doesn't change its speed class.", "2006-2010. Wii logosunun altında “Wii MotionPlus INSIDE” yazmaz. MotionPlus adaptörü takmak kumandanın türünü değiştirmez."),
            Gen::EarlyPlus => t("From late 2010. Says “Wii MotionPlus INSIDE”, but still uses the same Bluetooth identity as the original.", "2010 sonundan itibaren. “Wii MotionPlus INSIDE” yazar ama Bluetooth'ta hâlâ ilk kumandanın kimliğini kullanır."),
            Gen::Plus => t("The later Plus remotes, such as Mario and Luigi. They look like the first Plus, so connect yours to find out.", "Mario ve Luigi gibi sonraki Plus'lar. Dıştan ilk Plus'a benzer, hangisi olduğunu öğrenmek için bağla."),
        }
    }
    /// 0 = worst, 1 = average, 2 = best
    pub fn level(self) -> usize {
        self as usize
    }
    pub fn verdict(self) -> &'static str {
        match self {
            Gen::Original => t("The worst one you can use, but much better in 200 Hz mode", "Kullanabileceğin en kötüsü, ama 200 Hz modunda çok daha iyi"),
            Gen::EarlyPlus => t("Average, but as fast as the best one in 200 Hz mode", "Ortalama, ama 200 Hz modunda en iyisi kadar hızlı"),
            Gen::Plus => t("The best one, fast even without 200 Hz mode", "En iyisi, 200 Hz modu olmadan da hızlı"),
        }
    }
    /// (normal mode, 200 Hz mode): measured on 2026-12-23
    pub fn speed(self) -> (&'static str, &'static str) {
        match self {
            Gen::Original => (t("about 100 per second, 5.6 ms", "saniyede ~100 veri, 5,6 ms"), t("about 183 per second, 3.2 ms", "saniyede ~183 veri, 3,2 ms")),
            Gen::EarlyPlus => (t("about 100 per second, 5.6 ms", "saniyede ~100 veri, 5,6 ms"), t("about 198 per second, 2.6 ms", "saniyede ~198 veri, 2,6 ms")),
            Gen::Plus => (t("about 195 per second, 3.1 ms", "saniyede ~195 veri, 3,1 ms"), t("about 199 per second, 2.9 ms", "saniyede ~199 veri, 2,9 ms")),
        }
    }
}

pub struct Model {
    pub id: &'static str,
    en: &'static str,
    tr: &'static str,
    /// The oldest generation that came in this color
    from: Gen,
    pub png: &'static [u8],
}

impl Model {
    pub fn name(&self, g: Gen) -> String {
        format!("{} Wii Remote{}", t(self.en, self.tr), if g == Gen::Original { "" } else { " Plus" })
    }
    pub fn fits(&self, g: Gen) -> bool {
        g.level() >= self.from.level()
    }
}

macro_rules! model {
    ($id:literal, $en:literal, $tr:literal, $from:ident) => {
        Model { id: $id, en: $en, tr: $tr, from: Gen::$from, png: include_bytes!(concat!("../assets/", $id, ".png")) }
    };
}

pub const MODELS: [Model; 9] = [
    model!("white", "White", "Beyaz", Original),
    model!("black", "Black", "Siyah", Original),
    model!("blue", "Blue", "Mavi", Original),
    model!("pink", "Pink", "Pembe", Original),
    model!("red", "Red", "Kırmızı", EarlyPlus),
    model!("gold", "Zelda Gold", "Altın Zelda", EarlyPlus),
    model!("mario", "Mario", "Mario", Plus),
    model!("luigi", "Luigi", "Luigi", Plus),
    model!("toad", "Toad", "Toad", Plus),
];

/// The photo licenses require attribution.
pub fn credits() -> &'static str {
    t(
        "Wikimedia Commons (cropped and straightened):\n\
• White: Oh-moo, Gunnar.of, CC BY-SA 3.0\n\
• Black: PantheraLeo1359531, CC0\n\
• Blue, Pink, Red: recolored from the black one\n\
• Zelda Gold: Philip Terry Graham, CC0\n\
• Mario, Luigi: othree, CC BY 2.0\n\
• Toad: Toad40, CC BY 4.0",
        "Wikimedia Commons (kesildi ve düzleştirildi):\n\
• Beyaz: Oh-moo, Gunnar.of, CC BY-SA 3.0\n\
• Siyah: PantheraLeo1359531, CC0\n\
• Mavi, Pembe, Kırmızı: siyahtan renklendirildi\n\
• Altın Zelda: Philip Terry Graham, CC0\n\
• Mario, Luigi: othree, CC BY 2.0\n\
• Toad: Toad40, CC BY 4.0",
    )
}

/// A remote in the history. Older versions stored it as [photo, picked]; serde reads both.
#[derive(Clone, Default, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Entry {
    pub photo: String,
    pub picked: bool,
    pub gen: Option<Gen>,
    /// Last seen (unix seconds), 0 = unknown
    pub seen: u64,
}

impl Entry {
    pub fn gen(&self) -> Gen {
        self.gen.unwrap_or(Gen::Original)
    }
}

/// remote address -> entry
pub type Known = BTreeMap<String, Entry>;

pub fn index(id: &str) -> usize {
    MODELS.iter().position(|m| m.id == id).unwrap_or(0)
}

/// Adds the remote to the history; a photo that doesn't fit its generation is replaced with a fitting one nobody else uses. true = changed.
pub fn remember(known: &mut Known, key: &str, gen: Option<Gen>, now: u64) -> bool {
    let old = known.get(key).cloned();
    let mut e = old.clone().unwrap_or_default();
    // Once a first Plus has been recognized, a later failed read must not undo it.
    if gen.is_some() && !(e.gen == Some(Gen::EarlyPlus) && gen == Some(Gen::Original)) {
        e.gen = gen;
    }
    if now.saturating_sub(e.seen) > 60 {
        e.seen = now;
    }
    let g = e.gen();
    if !MODELS.iter().any(|m| m.id == e.photo && m.fits(g)) {
        let used = |id: &str| known.iter().any(|(k, v)| k != key && v.photo == id);
        let fit = || MODELS.iter().filter(|m| m.fits(g));
        e.photo = fit().find(|m| !used(m.id)).or_else(|| fit().next()).unwrap().id.into();
        e.picked = false;
    }
    let changed = old.as_ref() != Some(&e);
    if changed {
        known.insert(key.into(), e);
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_remote_gets_its_own_photo() {
        let mut k = Known::new();
        for i in 0..4 {
            assert!(remember(&mut k, &format!("{i}"), Some(Gen::Original), 100));
        }
        let mut ids: Vec<_> = k.values().map(|v| v.photo.clone()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), 4);
        assert!(!remember(&mut k, "3", Some(Gen::Original), 130)); // remembered, not saved again for nothing
        remember(&mut k, "9", Some(Gen::Original), 100); // the fifth one: repeats are fine but it must not crash
    }

    #[test]
    fn mismatched_photo_is_replaced() {
        let mut k = Known::new();
        k.insert("A".into(), Entry { photo: "mario".into(), picked: true, ..Default::default() });
        remember(&mut k, "A", Some(Gen::Original), 1);
        assert_eq!((k["A"].photo.as_str(), k["A"].picked), ("white", false));
        remember(&mut k, "A", Some(Gen::EarlyPlus), 1);
        remember(&mut k, "A", Some(Gen::Original), 1);
        assert_eq!(k["A"].gen(), Gen::EarlyPlus);
        let n = |g| MODELS.iter().filter(|m| m.fits(g)).count();
        assert_eq!((n(Gen::Original), n(Gen::EarlyPlus), n(Gen::Plus)), (4, 6, 9));
    }

    #[test]
    fn reads_old_settings_file() {
        let k: Known = serde_json::from_str(r#"{"A":["black",true],"B":["mpwhite",false]}"#).unwrap();
        assert_eq!(k["A"], Entry { photo: "black".into(), picked: true, ..Default::default() });
        let again: Known = serde_json::from_str(&serde_json::to_string(&k).unwrap()).unwrap();
        assert_eq!(k, again);
    }

    #[test]
    fn photos_decode() {
        for m in &MODELS {
            let i = image::load_from_memory(m.png).unwrap();
            assert!(i.height() > 150 && i.height() > i.width() * 2, "{}", m.id);
        }
    }
}
