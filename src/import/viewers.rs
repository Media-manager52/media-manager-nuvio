//! Match exported viewers by id. Names alone must never grant access to another person's history.
use super::*;

impl Import<'_> {
    pub(super) fn people(&mut self) -> Result<String> {
        let mut old = Vec::new();
        self.rows("viewers.jsonl", |_, v: OldViewer| {
            old.push(v);
            Ok(())
        })?;
        let new: Vec<Person> = match File::open(self.folder.join("people.json")) {
            Ok(file) => serde_json::from_reader(BufReader::new(file))
                .map_err(|e| anyhow::anyhow!("people.json kan ikke læses ved linje {} tegn {}", e.line(), e.column()))?,
            Err(e) if e.kind() == ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e).context("people.json kan ikke åbnes"),
        };
        let (mut added, mut kept, mut other_address) = (0, 0, 0);
        let mut ids = BTreeSet::new();
        if old.iter().any(|v| v.id.trim().is_empty() || !ids.insert(&v.id)) {
            bail!("viewers.jsonl: tomt eller gentaget person-id");
        }
        let mut destinations = BTreeSet::new();
        for person in &new {
            if !destinations.insert(&person.id) {
                bail!("people.json: gentaget person-id");
            }
            if person.id.trim().is_empty() || person.name.trim().is_empty() || person.token.is_empty() {
                bail!("people.json: en person mangler id, navn eller adresse");
            }
            let token_hash = hex::encode(Sha256::digest(&person.token));
            let exact = old.iter().find(|v| v.id == person.id);
            let by_name = old.iter().find(|v| same_name(&v.name, &person.name));
            if let Some(before) = exact.or(by_name) {
                if before.profile != person.profile {
                    bail!("people.json: en person har en anden profil end i det gamle Media Manager");
                }
                if exact.is_none() {
                    if token_hash != before.token_sha256
                        || self.person_id(&before.id)?.is_some()
                        || old.iter().filter(|v| same_name(&v.name, &person.name)).count() != 1
                        || new.iter().any(|p| p.id == before.id)
                    {
                        bail!("people.json: navnet alene kan ikke knytte en person til et nyt id");
                    }
                    self.aliases.insert(before.id.clone(), person.id.clone());
                }
                other_address += usize::from(token_hash != before.token_sha256);
            }
            // A person who is here already may have a new address or name.
            if self.check_person(&person.id, person.profile)? {
                kept += 1;
                continue;
            }
            let profile = serde_json::to_value(person.profile)?;
            self.tx
                .execute(
                    "INSERT INTO people(id,name,profile,token,dolby_vision,device,language,max_streams,expires_at,created_at)
                     VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
                    params![
                        person.id,
                        person.name.trim(),
                        profile.as_str(),
                        person.token,
                        person.dolby_vision,
                        person.device,
                        person.language,
                        person.max_streams,
                        person.expires_at,
                        if person.created_at > 0 { person.created_at } else { now() }
                    ],
                )
                .context("people.json: to personer har samme adresse")?;
            added += 1;
        }
        let mut missing = 0;
        for viewer in &old {
            let id = self.aliases.get(&viewer.id).unwrap_or(&viewer.id);
            missing += usize::from(!self.check_person(id, viewer.profile)?);
        }
        let mut line = format!("Personer: {added} flyttet, {kept} var her i forvejen");
        if missing > 0 {
            line += &format!("\n  OBS: {missing} mangler i people.json. Deres adresser virker ikke, før de er med.");
        }
        if other_address > 0 {
            line += &format!("\n  OBS: {other_address} har en anden adresse end før. Den gamle adresse virker ikke.");
        }
        Ok(line)
    }

    fn check_person(&self, id: &str, profile: Profile) -> Result<bool> {
        let saved: Option<String> = self.tx.query_row("SELECT profile FROM people WHERE id=?1", [id], |r| r.get(0)).optional()?;
        if let Some(value) = saved {
            if serde_json::to_value(profile)? != value {
                bail!("En eksisterende person har en anden profil end i eksporten.");
            }
            return Ok(true);
        }
        Ok(false)
    }

    pub(super) fn person_id(&self, id: &str) -> Result<Option<String>> {
        let id = self.aliases.get(id).map_or(id, String::as_str);
        Ok(self.tx.query_row("SELECT id FROM people WHERE id=?1", [id], |r| r.get(0)).optional()?)
    }
}

/// Åse and åse are one name.
fn same_name(a: &str, b: &str) -> bool {
    use unicode_normalization::UnicodeNormalization;
    let key = |name: &str| name.trim().nfc().collect::<String>().to_lowercase();
    !a.trim().is_empty() && key(a) == key(b)
}
