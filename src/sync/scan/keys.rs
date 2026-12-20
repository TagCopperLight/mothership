use crate::{
    fleet::Fleet,
    sync::item::{Change, Item, Section},
    sync::kind::Kind,
    trust::{self, Sort},
};
use anyhow::Result;

pub fn untrusted(fleet: &Fleet) -> Result<Vec<Item>> {
    let keys = trust::machine_keys(fleet)?;
    let mut needed = false;
    for key in &keys {
        if !key.trusted
            && match key.sort {
                Sort::Age => trust::guards_secrets(fleet, &key.target)?,
                Sort::Ssh | Sort::Signing => true,
            }
        {
            needed = true;
            break;
        }
    }
    if !needed {
        return Ok(Vec::new());
    }
    let Some(command) = trust::trust_command_from(fleet, &keys) else {
        return Ok(Vec::new());
    };
    let mut item = Item::new(Kind::Key, Change::Added, &fleet.name, "not trusted").noting(format!(
        "run `{command}` on a machine that signs for the fleet"
    ));
    item.section = Section::Attention;
    Ok(vec![item])
}
