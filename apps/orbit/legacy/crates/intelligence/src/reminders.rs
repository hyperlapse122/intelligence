use crate::{Error, Item, Session, Sources, valid_id};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct Link {
    source: String,
    item: String,
    due: u64,
}

pub struct Reminder<'a> {
    pub id: &'a str,
    pub due: u64,
    pub source: &'a str,
    pub item: &'a Item,
}

impl Session<'_> {
    /// Link a selected personal document without turning its contents into agent instructions.
    pub fn remind(
        &mut self,
        sources: &Sources,
        id: &str,
        source: &str,
        item: &str,
        generation: u64,
        due: u64,
    ) -> Result<(), Error> {
        if !valid_id(id) || due > 253402300799 {
            return Err(Error::Invalid);
        }
        let (_, current) = sources
            .personal_item(self.person, source, item)
            .ok_or(Error::Missing)?;
        if current != generation {
            return Err(Error::Conflict);
        }
        let link = Link {
            source: source.into(),
            item: item.into(),
            due,
        };
        if let Some(old) = self.data.reminders.get(id) {
            return if old == &link {
                Ok(())
            } else {
                Err(Error::Conflict)
            };
        }
        self.data.reminders.insert(id.into(), link);
        Ok(())
    }

    pub fn due_reminders<'a>(&'a self, sources: &'a Sources, now: u64) -> Vec<Reminder<'a>> {
        let mut due: Vec<_> = self
            .data
            .reminders
            .iter()
            .filter(|(_, link)| link.due <= now)
            .filter_map(|(id, link)| {
                let (item, _) = sources.personal_item(self.person, &link.source, &link.item)?;
                Some(Reminder {
                    id,
                    due: link.due,
                    source: &link.source,
                    item,
                })
            })
            .collect();
        due.sort_by_key(|r| r.due);
        due
    }

    pub fn dismiss_reminder(&mut self, id: &str) -> bool {
        self.data.reminders.remove(id).is_some()
    }
}
