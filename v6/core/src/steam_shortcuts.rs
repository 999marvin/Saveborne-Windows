//! Lossless binary KeyValues shortcut transformations. No filesystem writes or
//! Steam process control. Publishing requires an owned launcher, stopped Steam,
//! a checked original-file identity and a recoverable native transaction.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::HashSet, path::{Path,PathBuf},io::Read};

const LIMIT: usize = 8 * 1024 * 1024;
#[derive(Clone, PartialEq, Eq)]
struct Node {
    name: Vec<u8>,
    value: Value,
}
#[derive(Clone, PartialEq, Eq)]
enum Value {
    Object(Vec<Node>),
    String(Vec<u8>),
    Fixed(u8, Vec<u8>),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SteamShortcutError {
    InvalidDocument,
    UnsupportedType,
    Limit,
    InvalidSpec,
    OwnershipRequired,
    OwnershipMismatch,
    EntryMissing,
    ExternalEdit,
    AppIdCollision,
    Changed,
}
struct Parser<'a> {
    bytes: &'a [u8],
    position: usize,
    nodes: usize,
}
impl<'a> Parser<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8], SteamShortcutError> {
        let end = self
            .position
            .checked_add(len)
            .filter(|end| *end <= self.bytes.len())
            .ok_or(SteamShortcutError::InvalidDocument)?;
        let bytes = &self.bytes[self.position..end];
        self.position = end;
        Ok(bytes)
    }
    fn string(&mut self) -> Result<Vec<u8>, SteamShortcutError> {
        let tail = &self.bytes[self.position..];
        let size = tail
            .iter()
            .position(|v| *v == 0)
            .filter(|size| *size <= 131072)
            .ok_or(SteamShortcutError::InvalidDocument)?;
        let text = self.take(size)?.to_vec();
        self.take(1)?;
        Ok(text)
    }
    fn object(&mut self, depth: usize) -> Result<Vec<Node>, SteamShortcutError> {
        if depth > 32 {
            return Err(SteamShortcutError::Limit);
        }
        let mut result = Vec::new();
        loop {
            let kind = self.take(1)?[0];
            if kind == 8 {
                return Ok(result);
            }
            self.nodes += 1;
            if self.nodes > 100_000 {
                return Err(SteamShortcutError::Limit);
            }
            let name = self.string()?;
            if name.is_empty() {
                return Err(SteamShortcutError::InvalidDocument);
            }
            let value = match kind {
                0 => Value::Object(self.object(depth + 1)?),
                1 => Value::String(self.string()?),
                2 | 3 | 4 | 6 => Value::Fixed(kind, self.take(4)?.to_vec()),
                7 => Value::Fixed(kind, self.take(8)?.to_vec()),
                _ => return Err(SteamShortcutError::UnsupportedType),
            };
            result.push(Node { name, value });
        }
    }
}
fn parse(bytes: &[u8]) -> Result<Vec<Node>, SteamShortcutError> {
    if bytes.len() > LIMIT {
        return Err(SteamShortcutError::Limit);
    }
    let mut parser = Parser {
        bytes,
        position: 0,
        nodes: 0,
    };
    let root = parser.object(0)?;
    if parser.position != bytes.len() {
        return Err(SteamShortcutError::InvalidDocument);
    }
    Ok(root)
}
fn encode(nodes: &[Node], bytes: &mut Vec<u8>) {
    for node in nodes {
        bytes.push(match &node.value {
            Value::Object(_) => 0,
            Value::String(_) => 1,
            Value::Fixed(kind, _) => *kind,
        });
        bytes.extend(&node.name);
        bytes.push(0);
        match &node.value {
            Value::Object(children) => encode(children, bytes),
            Value::String(text) => {
                bytes.extend(text);
                bytes.push(0);
            }
            Value::Fixed(_, raw) => bytes.extend(raw),
        }
    }
    bytes.push(8);
}
fn encoded(nodes: &[Node]) -> Result<Vec<u8>, SteamShortcutError> {
    let mut bytes = Vec::new();
    encode(nodes, &mut bytes);
    if bytes.len() > LIMIT {
        return Err(SteamShortcutError::Limit);
    }
    if parse(&bytes)? != nodes {
        return Err(SteamShortcutError::InvalidDocument);
    }
    Ok(bytes)
}
fn index(nodes: &[Node], key: &[u8]) -> Result<Option<usize>, SteamShortcutError> {
    let mut found = None;
    for (index, node) in nodes.iter().enumerate() {
        if node.name.eq_ignore_ascii_case(key) {
            if found.is_some() {
                return Err(SteamShortcutError::InvalidDocument);
            }
            found = Some(index);
        }
    }
    Ok(found)
}
fn entries(root: &mut [Node]) -> Result<&mut Vec<Node>, SteamShortcutError> {
    let at = index(root, b"shortcuts")?.ok_or(SteamShortcutError::InvalidDocument)?;
    let Value::Object(entries) = &mut root[at].value else {
        return Err(SteamShortcutError::InvalidDocument);
    };
    let mut indices = HashSet::new();
    if entries.len() > 5000 {
        return Err(SteamShortcutError::Limit);
    }
    for entry in entries.iter() {
        let number = std::str::from_utf8(&entry.name)
            .ok()
            .filter(|s| !s.is_empty() && s.bytes().all(|v| v.is_ascii_digit()))
            .and_then(|s| s.parse::<u32>().ok())
            .ok_or(SteamShortcutError::InvalidDocument)?;
        if !indices.insert(number) || !matches!(entry.value, Value::Object(_)) {
            return Err(SteamShortcutError::InvalidDocument);
        }
    }
    Ok(entries)
}
fn field<'a>(nodes: &'a [Node], key: &[u8]) -> Result<Option<&'a Value>, SteamShortcutError> {
    Ok(index(nodes, key)?.map(|at| &nodes[at].value))
}
fn app_id(nodes: &[Node]) -> Result<Option<u32>, SteamShortcutError> {
    match field(nodes, b"appid")? {
        None => Ok(None),
        Some(Value::Fixed(2, raw)) if raw.len() == 4 => {
            Ok(Some(u32::from_le_bytes(raw.as_slice().try_into().unwrap())))
        }
        _ => Err(SteamShortcutError::InvalidDocument),
    }
}
fn value_string(text: &str) -> Value {
    Value::String(text.as_bytes().to_vec())
}
fn set(nodes: &mut Vec<Node>, name: &str, value: Value) -> Result<(), SteamShortcutError> {
    if let Some(at) = index(nodes, name.as_bytes())? {
        nodes[at].value = value;
    } else {
        nodes.push(Node {
            name: name.as_bytes().to_vec(),
            value,
        });
    }
    Ok(())
}
fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn binding_valid(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()) && id == id.to_ascii_lowercase()
}
pub(crate) fn account_valid(id: &str) -> bool {
    crate::steam_accounts::instance_id_valid(id)
        || !id.is_empty() && id.len() <= 20 && id.bytes().all(|v| v.is_ascii_digit())
}
const OWNED_FIELDS: [&str; 5] = [
    "AppName",
    "Exe",
    "StartDir",
    "ShortcutPath",
    "LaunchOptions",
];
fn owned_hash(nodes: &[Node]) -> Result<String, SteamShortcutError> {
    let mut fields = Vec::new();
    for name in OWNED_FIELDS {
        fields.push(Node {
            name: name.as_bytes().to_vec(),
            value: field(nodes, name.as_bytes())?
                .ok_or(SteamShortcutError::OwnershipMismatch)?
                .clone(),
        });
    }
    Ok(digest(&encoded(&fields)?))
}
fn crc32(bytes: &[u8]) -> u32 {
    let mut value = !0u32;
    for byte in bytes {
        value ^= *byte as u32;
        for _ in 0..8 {
            value = (value >> 1) ^ (0xedb88320u32.wrapping_mul(value & 1));
        }
    }
    !value
}
pub struct SteamShortcutSpec {
    /// Host-registered account-instance ID, scoped to a selected Steam install
    /// and user. This must not be a global Steam user ID shared across installs.
    pub account: String,
    pub binding: String,
    pub title: String,
    pub wrapper: PathBuf,
}
/// Store inside the encrypted profile only after a checked publish succeeds.
/// A textual ShortcutPath prefix alone never grants ownership of an entry.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SteamShortcutOwnership {
    account: String,
    binding: String,
    fields_hash: String,
}
impl SteamShortcutOwnership {
    pub(crate) fn valid(&self) -> bool {
        account_valid(&self.account)
            && binding_valid(&self.binding)
            && self.fields_hash.len() == 64
            && self.fields_hash.bytes().all(|v| v.is_ascii_hexdigit())
    }
    pub fn account(&self) -> &str {
        &self.account
    }
    pub fn binding(&self) -> &str {
        &self.binding
    }
}
// Bytes may contain private launch arguments. No Debug/Serialize or logging.
pub struct SteamShortcutPlan {
    account: String,
    before: Option<Vec<u8>>,
    after: Vec<u8>,
    receipt: Option<SteamShortcutOwnership>,
    app_id: u32,
}
impl SteamShortcutPlan {
    /// Fill an empty icon or upgrade its exact cached image to a Windows ICO.
    pub(crate) fn with_icon(mut self,path:&Path)->Result<Self,SteamShortcutError>{
        if !valid_steam_image(path){return Err(SteamShortcutError::InvalidSpec);}
        let binding=self.receipt.as_ref().ok_or(SteamShortcutError::OwnershipRequired)?.binding.clone();let mut root=parse(&self.after)?;let items=entries(&mut root)?;let at=locate(items,&binding)?.ok_or(SteamShortcutError::EntryMissing)?;
        let Value::Object(fields)=&mut items[at].value else{return Err(SteamShortcutError::InvalidDocument)};
        match field(fields,b"icon")? {
            Some(Value::String(value)) if !value.is_empty() => {
                let matching_image = std::str::from_utf8(value).ok()
                    .and_then(|value| steam_image_bytes(Path::new(value)))
                    .filter(|bytes| crate::game_catalog::media::image_dimensions(bytes).is_some())
                    .is_some_and(|bytes| path.extension().and_then(|ext|ext.to_str()).is_some_and(|ext|ext.eq_ignore_ascii_case("ico"))
                        && path.file_stem().and_then(|stem| stem.to_str()) == Some(digest(&bytes).as_str()));
                if !matching_image { return Ok(self); }
            }
            Some(Value::String(_)) | None => {}
            _ => return Err(SteamShortcutError::InvalidDocument),
        }
        set(fields,"icon",value_string(path.to_str().ok_or(SteamShortcutError::InvalidSpec)?))?;self.after=encoded(&root)?;Ok(self)
    }
    pub fn account(&self) -> &str {
        &self.account
    }
    pub fn bytes(&self) -> &[u8] {
        &self.after
    }
    pub fn receipt(&self) -> Option<&SteamShortcutOwnership> {
        self.receipt.as_ref()
    }
    pub fn app_id(&self) -> u32 {
        self.app_id
    }
    pub fn expected_before_sha256(&self) -> Option<String> {
        self.before.as_ref().map(|bytes| digest(bytes))
    }
    pub fn undo_if_unchanged(
        &self,
        account: &str,
        current: &[u8],
    ) -> Result<Option<&[u8]>, SteamShortcutError> {
        if account != self.account {
            return Err(SteamShortcutError::OwnershipMismatch);
        }
        if current != self.after {
            return Err(SteamShortcutError::Changed);
        }
        Ok(self.before.as_deref())
    }
}
fn steam_image_bytes(path: &Path) -> Option<Vec<u8>> {
    crate::discovery_fs::checked_local_path(path).ok()?;
    let mut bytes=Vec::new();
    crate::snapshot_source::open_source(path).ok()?.take(8*1024*1024+1).read_to_end(&mut bytes).ok()?;
    (bytes.len()<=8*1024*1024).then_some(bytes)
}
pub(crate) fn valid_steam_image(path:&Path)->bool {
    let Some(bytes)=steam_image_bytes(path) else { return false; };
    if bytes.starts_with(&[0,0,1,0,1,0]) {
        let Some(header)=bytes.get(..22) else { return false; };
        let size=u32::from_le_bytes(header[14..18].try_into().unwrap()) as usize;
        let offset=u32::from_le_bytes(header[18..22].try_into().unwrap()) as usize;
        let width=if header[6]==0 {256} else {header[6] as u32};
        let height=if header[7]==0 {256} else {header[7] as u32};
        return offset==22 && size==bytes.len()-22
            && header[8..14]==[0,0,1,0,32,0]
            && crate::game_catalog::media::image_dimensions(&bytes[22..])==Some((width,height,"png"));
    }
    crate::game_catalog::media::image_dimensions(&bytes).is_some_and(|(w,h,_)|
        w>0 && h>0 && w<=8192 && h<=8192 && (w as u64)*(h as u64)<=32*1024*1024)
}
fn locate(entries: &[Node], binding: &str) -> Result<Option<usize>, SteamShortcutError> {
    let marker = format!("saveborne:{binding}");
    let mut found = None;
    for (at, entry) in entries.iter().enumerate() {
        let Value::Object(fields) = &entry.value else {
            return Err(SteamShortcutError::InvalidDocument);
        };
        if field(fields, b"ShortcutPath")? == Some(&value_string(&marker)) {
            if found.is_some() {
                return Err(SteamShortcutError::OwnershipMismatch);
            }
            found = Some(at);
        }
    }
    Ok(found)
}
fn check_owner(
    fields: &[Node],
    receipt: &SteamShortcutOwnership,
    account: &str,
    binding: &str,
) -> Result<(), SteamShortcutError> {
    if !receipt.valid() || receipt.account != account || receipt.binding != binding {
        return Err(SteamShortcutError::OwnershipMismatch);
    }
    if owned_hash(fields)? != receipt.fields_hash {
        return Err(SteamShortcutError::ExternalEdit);
    }
    Ok(())
}
fn renumber(entries: &mut [Node]) {
    for (index, entry) in entries.iter_mut().enumerate() {
        entry.name = index.to_string().into_bytes();
    }
}
pub fn plan_steam_shortcut(
    input: Option<&[u8]>,
    spec: &SteamShortcutSpec,
    previous: Option<&SteamShortcutOwnership>,
) -> Result<SteamShortcutPlan, SteamShortcutError> {
    if !binding_valid(&spec.binding)
        || !account_valid(&spec.account)
        || spec.title.trim().is_empty()
        || spec.title.len() > 1024
        || spec.title.chars().any(char::is_control)
        || crate::discovery_fs::checked_local_path(&spec.wrapper).is_err()
        || !crate::discovery_fs::checked_metadata(&spec.wrapper)
            .is_ok_and(|m| m.is_some_and(|m| m.is_file()))
    {
        return Err(SteamShortcutError::InvalidSpec);
    }
    let executable = format!(
        "\"{}\"",
        spec.wrapper
            .to_str()
            .ok_or(SteamShortcutError::InvalidSpec)?
    );
    let directory = format!(
        "\"{}\"",
        spec.wrapper
            .parent()
            .and_then(|p| p.to_str())
            .ok_or(SteamShortcutError::InvalidSpec)?
    );
    let mut root = match input {
        Some(bytes) => parse(bytes)?,
        None => vec![Node {
            name: b"shortcuts".to_vec(),
            value: Value::Object(vec![]),
        }],
    };
    let items = entries(&mut root)?;
    let at = locate(items, &spec.binding)?;
    let mut fields = if let Some(at) = at {
        let Value::Object(fields) = &items[at].value else {
            return Err(SteamShortcutError::InvalidDocument);
        };
        check_owner(
            fields,
            previous.ok_or(SteamShortcutError::OwnershipRequired)?,
            &spec.account,
            &spec.binding,
        )?;
        fields.clone()
    } else {
        if let Some(receipt) = previous {
            if !receipt.valid() || receipt.account != spec.account || receipt.binding != spec.binding {
                return Err(SteamShortcutError::OwnershipMismatch);
            }
            // Steam or the user may have removed the entry after publication.
            // Recreate only when no surviving shortcut still launches this ID.
            // A stripped ownership marker must never create a second launcher.
            for item in items.iter() {
                let Value::Object(fields) = &item.value else { unreachable!() };
                if matches!(field(fields, b"LaunchOptions")?, Some(Value::String(options))
                    if options.windows(spec.binding.len()).any(|part| part == spec.binding.as_bytes())) {
                    return Err(SteamShortcutError::OwnershipMismatch);
                }
            }
        }
        if items.len() >= 5000 {
            return Err(SteamShortcutError::Limit);
        }
        let mut fields = Vec::new();
        for (name, value) in [
            ("IsHidden", 0),
            ("AllowDesktopConfig", 1),
            ("AllowOverlay", 1),
            ("OpenVR", 0),
            ("Devkit", 0),
            ("DevkitOverrideAppID", 0),
            ("LastPlayTime", 0),
        ] {
            set(
                &mut fields,
                name,
                Value::Fixed(2, (value as u32).to_le_bytes().to_vec()),
            )?;
        }
        for name in ["icon", "DevkitGameID", "FlatpakAppID"] {
            set(&mut fields, name, value_string(""))?;
        }
        set(&mut fields, "tags", Value::Object(vec![]))?;
        fields
    };
    let id = app_id(&fields)?
        .unwrap_or_else(|| crc32(format!("{executable}{}", spec.title).as_bytes()) | 0x80000000);
    for (other, item) in items.iter().enumerate() {
        if Some(other) != at {
            let Value::Object(fields) = &item.value else {
                unreachable!()
            };
            if app_id(fields)? == Some(id) {
                return Err(SteamShortcutError::AppIdCollision);
            }
        }
    }
    for (name, value) in [
        ("AppName", spec.title.clone()),
        ("Exe", executable),
        ("StartDir", directory),
        ("ShortcutPath", format!("saveborne:{}", spec.binding)),
        ("LaunchOptions", format!("--launch-id {}", spec.binding)),
    ] {
        set(&mut fields, name, value_string(&value))?;
    }
    set(
        &mut fields,
        "appid",
        Value::Fixed(2, id.to_le_bytes().to_vec()),
    )?;
    let receipt = SteamShortcutOwnership {
        account: spec.account.clone(),
        binding: spec.binding.clone(),
        fields_hash: owned_hash(&fields)?,
    };
    if let Some(at) = at {
        items[at].value = Value::Object(fields);
    } else {
        items.push(Node {
            name: items.len().to_string().into_bytes(),
            value: Value::Object(fields),
        });
    }
    renumber(items);
    let after = encoded(&root)?;
    Ok(SteamShortcutPlan {
        account: spec.account.clone(),
        before: input.map(<[u8]>::to_vec),
        after,
        receipt: Some(receipt),
        app_id: id,
    })
}
pub fn plan_remove_steam_shortcut(
    input: &[u8],
    account: &str,
    receipt: &SteamShortcutOwnership,
) -> Result<SteamShortcutPlan, SteamShortcutError> {
    if !receipt.valid() || receipt.account != account {
        return Err(SteamShortcutError::OwnershipMismatch);
    }
    let mut root = parse(input)?;
    let items = entries(&mut root)?;
    let at = locate(items, &receipt.binding)?.ok_or(SteamShortcutError::EntryMissing)?;
    let Value::Object(fields) = &items[at].value else {
        unreachable!()
    };
    check_owner(fields, receipt, &receipt.account, &receipt.binding)?;
    let id = app_id(fields)?.ok_or(SteamShortcutError::InvalidDocument)?;
    items.remove(at);
    renumber(items);
    let after = encoded(&root)?;
    Ok(SteamShortcutPlan {
        account: account.into(),
        before: Some(input.to_vec()),
        after,
        receipt: None,
        app_id: id,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn windows_icon_upgrades_matching_image_and_refuses_malformed_containers() {
        use base64::Engine as _;
        let fixture=Fixture::new();
        let png=base64::engine::general_purpose::STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC1lEQVR42mP8/x8AAwMCAO+a4xkAAAAASUVORK5CYII=").unwrap();
        let source=fixture.0.join("original.png");
        std::fs::write(&source,&png).unwrap();
        let icon=fixture.0.join(format!("{}.ico",digest(&png)));
        let mut bytes=vec![0,0,1,0,1,0,1,1,0,0,1,0,32,0];
        bytes.extend_from_slice(&(png.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&22u32.to_le_bytes());
        bytes.extend_from_slice(&png);
        std::fs::write(&icon,&bytes).unwrap();
        assert!(valid_steam_image(&icon));
        let added=plan_steam_shortcut(None,&fixture.spec(),None).unwrap().with_icon(&source).unwrap();
        let upgraded=plan_steam_shortcut(Some(added.bytes()),&fixture.spec(),added.receipt()).unwrap().with_icon(&icon).unwrap();
        assert!(contains(upgraded.bytes(),icon.to_str().unwrap().as_bytes()));
        assert!(upgraded.receipt()==added.receipt());
        let custom=fixture.0.join("custom.ico");
        std::fs::write(&custom,&bytes).unwrap();
        let original=plan_steam_shortcut(None,&fixture.spec(),None).unwrap().with_icon(&custom).unwrap();
        let kept=plan_steam_shortcut(Some(original.bytes()),&fixture.spec(),original.receipt()).unwrap().with_icon(&icon).unwrap();
        assert!(contains(kept.bytes(),custom.to_str().unwrap().as_bytes()));
        bytes[18]=23;
        std::fs::write(&icon,&bytes).unwrap();
        assert!(!valid_steam_image(&icon));
        bytes[18]=22;
        bytes[6]=2;
        std::fs::write(&icon,&bytes).unwrap();
        assert!(!valid_steam_image(&icon));
        bytes.truncate(20);
        std::fs::write(&icon,&bytes).unwrap();
        assert!(!valid_steam_image(&icon));
    }
    struct Fixture(PathBuf);
    #[test]
    fn deleted_owned_shortcut_can_be_readded_without_changing_other_entries() {
        let fixture=Fixture::new();
        let spec=fixture.spec();
        let before=original();
        let added=plan_steam_shortcut(Some(&before),&spec,None).unwrap();
        // Steam no longer contains our entry, but the protected receipt remains.
        let recreated=plan_steam_shortcut(Some(&before),&spec,added.receipt()).unwrap();
        assert_eq!(recreated.bytes(),added.bytes());
        assert!(contains(recreated.bytes(),ENTRY));
        let retry=plan_steam_shortcut(Some(recreated.bytes()),&spec,recreated.receipt()).unwrap();
        assert_eq!(retry.bytes(),recreated.bytes());
        let mut wrong=added.receipt().unwrap().clone();
        wrong.account="456".into();
        assert!(matches!(plan_steam_shortcut(Some(&before),&spec,Some(&wrong)),Err(SteamShortcutError::OwnershipMismatch)));
    }
    #[test]
    fn missing_marker_on_surviving_launcher_refuses_duplicate_recreation() {
        let fixture=Fixture::new();
        let spec=fixture.spec();
        let added=plan_steam_shortcut(None,&spec,None).unwrap();
        let mut document=parse(added.bytes()).unwrap();
        let Value::Object(fields)=&mut entries(&mut document).unwrap()[0].value else{panic!()};
        set(fields,"ShortcutPath",value_string("")).unwrap();
        let changed=encoded(&document).unwrap();
        assert!(matches!(plan_steam_shortcut(Some(&changed),&spec,added.receipt()),Err(SteamShortcutError::OwnershipMismatch)));
        assert!(matches!(plan_remove_steam_shortcut(&changed,&spec.account,added.receipt().unwrap()),Err(SteamShortcutError::EntryMissing)));
    }
    impl Fixture {
        fn new() -> Self {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let root =
                std::env::temp_dir().join(format!("saveborne-steam-{}-{now}", std::process::id()));
            std::fs::create_dir(&root).unwrap();
            for name in ["Saveborne Helper.exe", "Updated Helper.exe"] {
                std::fs::write(
                    root.join(name),
                    b"synthetic launcher placeholder, never executed",
                )
                .unwrap();
            }
            Self(root)
        }
        fn spec(&self) -> SteamShortcutSpec {
            SteamShortcutSpec {
                account: "123".into(),
                binding: "a".repeat(32),
                title: "Game 日本語".into(),
                wrapper: self.0.join("Saveborne Helper.exe"),
            }
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let expected = std::fs::canonicalize(std::env::temp_dir())
                .unwrap()
                .join(self.0.file_name().unwrap());
            assert_eq!(std::fs::canonicalize(&self.0).unwrap(), expected);
            std::fs::remove_dir_all(&self.0).unwrap();
        }
    }
    // Independent wire fixture: unrelated shortcut, nested tags, opaque string
    // bytes and unknown scalar metadata. It must survive edits byte-for-byte.
    const ENTRY:&[u8]=b"\x000\0\x01AppName\0My game\0\x02appid\0\x2a\0\0\0\x01Private\0\xff\xfe\0\x00tags\0\x010\0co-op\0\x08\x03FutureFloat\0\xff\xff\xff\xff\x08";
    fn original() -> Vec<u8> {
        let mut raw = b"\0shortcuts\0".to_vec();
        raw.extend(ENTRY);
        raw.extend(b"\x08\x07TopFuture\0\x01\x02\x03\x04\x05\x06\x07\x08\x08");
        raw
    }
    fn contains(bytes: &[u8], part: &[u8]) -> bool {
        bytes.windows(part.len()).any(|bytes| bytes == part)
    }
    #[test]
    fn add_repair_and_remove_preserve_foreign_bytes_user_settings_and_assigned_app_id() {
        assert_eq!(crc32(b"123456789"), 0xcbf43926);
        let fixture = Fixture::new();
        let spec = fixture.spec();
        let before = original();
        assert!(parse(&before).is_ok());
        let added = plan_steam_shortcut(Some(&before), &spec, None).unwrap();
        assert!(contains(added.bytes(), ENTRY));
        assert!(contains(
            added.bytes(),
            format!("--launch-id {}", spec.binding).as_bytes()
        ));
        let same = plan_steam_shortcut(Some(added.bytes()), &spec, added.receipt()).unwrap();
        assert_eq!(same.bytes(), added.bytes());
        // Simulate Steam assigning an ID and the user editing non-owned settings.
        let mut document = parse(added.bytes()).unwrap();
        let list = entries(&mut document).unwrap();
        let Value::Object(fields) = &mut list[1].value else {
            panic!("fixture shape")
        };
        set(
            fields,
            "appid",
            Value::Fixed(2, 1234567u32.to_le_bytes().to_vec()),
        )
        .unwrap();
        set(fields, "icon", value_string("user-selected-art.png")).unwrap();
        set(
            fields,
            "AllowOverlay",
            Value::Fixed(2, 0u32.to_le_bytes().to_vec()),
        )
        .unwrap();
        set(
            fields,
            "tags",
            Value::Object(vec![Node {
                name: b"0".to_vec(),
                value: value_string("My favorites"),
            }]),
        )
        .unwrap();
        let changed = encoded(&document).unwrap();
        let mut update = fixture.spec();
        update.title = "Renamed game".into();
        update.wrapper = fixture.0.join("Updated Helper.exe");
        let repaired = plan_steam_shortcut(Some(&changed), &update, added.receipt()).unwrap();
        assert_eq!(repaired.app_id(), 1234567);
        assert!(contains(repaired.bytes(), ENTRY));
        assert!(contains(repaired.bytes(), b"user-selected-art.png"));
        assert!(contains(repaired.bytes(), b"My favorites"));
        let removed = plan_remove_steam_shortcut(
            repaired.bytes(),
            &spec.account,
            repaired.receipt().unwrap(),
        )
        .unwrap();
        assert!(removed.receipt().is_none());
        assert!(contains(removed.bytes(), ENTRY));
        let mut parsed = parse(removed.bytes()).unwrap();
        assert_eq!(entries(&mut parsed).unwrap().len(), 1);
        assert_eq!(
            removed
                .undo_if_unchanged(&spec.account, removed.bytes())
                .unwrap()
                .unwrap(),
            repaired.bytes()
        );
        let mut concurrent = before.clone();
        let at = concurrent
            .windows(7)
            .position(|bytes| bytes == b"My game")
            .unwrap();
        concurrent[at..at + 7].copy_from_slice(b"My edit");
        assert!(matches!(
            removed.undo_if_unchanged(&spec.account, &concurrent),
            Err(SteamShortcutError::Changed)
        ));
        assert_eq!(
            added
                .undo_if_unchanged(&spec.account, added.bytes())
                .unwrap()
                .unwrap(),
            before
        );
    }
    #[test]
    fn ownership_and_collision_guards_refuse_to_take_over_or_overwrite_user_changes() {
        let fixture = Fixture::new();
        let spec = fixture.spec();
        let added = plan_steam_shortcut(None, &spec, None).unwrap();
        assert!(
            added
                .undo_if_unchanged(&spec.account, added.bytes())
                .unwrap()
                .is_none()
        );
        assert!(matches!(
            plan_steam_shortcut(Some(added.bytes()), &spec, None),
            Err(SteamShortcutError::OwnershipRequired)
        ));
        let mut wrong = fixture.spec();
        wrong.account = "456".into();
        assert!(matches!(
            plan_remove_steam_shortcut(added.bytes(), &wrong.account, added.receipt().unwrap()),
            Err(SteamShortcutError::OwnershipMismatch)
        ));
        assert!(matches!(
            added.undo_if_unchanged(&wrong.account, added.bytes()),
            Err(SteamShortcutError::OwnershipMismatch)
        ));
        assert!(matches!(
            plan_steam_shortcut(Some(added.bytes()), &wrong, added.receipt()),
            Err(SteamShortcutError::OwnershipMismatch)
        ));
        let mut collision = fixture.spec();
        collision.binding = "b".repeat(32);
        assert!(matches!(
            plan_steam_shortcut(Some(added.bytes()), &collision, None),
            Err(SteamShortcutError::AppIdCollision)
        ));
        let mut doc = parse(added.bytes()).unwrap();
        let list = entries(&mut doc).unwrap();
        let Value::Object(fields) = &mut list[0].value else {
            panic!("fixture shape")
        };
        set(fields, "LaunchOptions", value_string("user-edited-options")).unwrap();
        let edited = encoded(&doc).unwrap();
        assert!(matches!(
            plan_steam_shortcut(Some(&edited), &spec, added.receipt()),
            Err(SteamShortcutError::ExternalEdit)
        ));
        assert!(matches!(
            plan_remove_steam_shortcut(&edited, &spec.account, added.receipt().unwrap()),
            Err(SteamShortcutError::ExternalEdit)
        ));
        assert!(matches!(
            plan_remove_steam_shortcut(&original(), &spec.account, added.receipt().unwrap()),
            Err(SteamShortcutError::EntryMissing)
        ));
    }
    #[test]
    fn ownership_metadata_round_trips_in_encrypted_profile_without_rotating_keys() {
        let fixture = Fixture::new();
        let spec = fixture.spec();
        let plan = plan_steam_shortcut(None, &spec, None).unwrap();
        let mut config = crate::SaveborneConfiguration::fresh().unwrap();
        let key = [b'2'; 64];
        let recovery = config.backup_key().unwrap();
        assert!(
            config
                .steam_shortcut_ownership(&spec.account, &spec.binding)
                .unwrap()
                .is_none()
        );
        config
            .record_published_steam_shortcut(plan.receipt().unwrap())
            .unwrap();
        let profile = fixture.0.join("Profile");
        std::fs::create_dir(&profile).unwrap();
        let store = crate::ConfigurationStore::open(&profile).unwrap();
        let revision = store.save(&config, &key, None).unwrap();
        let (mut loaded, _) = store.load(&key).unwrap().unwrap();
        let receipt = loaded
            .steam_shortcut_ownership(&spec.account, &spec.binding)
            .unwrap()
            .unwrap();
        assert!(
            receipt.valid()
                && receipt.account() == spec.account
                && receipt.binding() == spec.binding
        );
        assert!(loaded.backup_key().unwrap().as_slice() == recovery.as_slice());
        assert!(plan_steam_shortcut(Some(plan.bytes()), &spec, Some(&receipt)).is_ok());
        loaded
            .forget_removed_steam_shortcut(&spec.account, &spec.binding)
            .unwrap();
        store.save(&loaded, &key, Some(&revision)).unwrap();
        assert!(
            store
                .load(&key)
                .unwrap()
                .unwrap()
                .0
                .steam_shortcut_ownership(&spec.account, &spec.binding)
                .unwrap()
                .is_none()
        );
    }
    #[test]
    fn malformed_truncated_unknown_and_ambiguous_documents_fail_without_lossy_repair() {
        let fixture = Fixture::new();
        let spec = fixture.spec();
        let raw = original();
        for end in 0..raw.len() {
            assert!(plan_steam_shortcut(Some(&raw[..end]), &spec, None).is_err());
        }
        let mut trailing = raw.clone();
        trailing.push(0);
        assert!(matches!(
            plan_steam_shortcut(Some(&trailing), &spec, None),
            Err(SteamShortcutError::InvalidDocument)
        ));
        assert!(matches!(
            plan_steam_shortcut(Some(b"\0shortcuts\0\x05unhandled\0\x08\x08"), &spec, None),
            Err(SteamShortcutError::UnsupportedType)
        ));
        let added = plan_steam_shortcut(None, &spec, None).unwrap();
        let mut doc = parse(added.bytes()).unwrap();
        let list = entries(&mut doc).unwrap();
        let Value::Object(fields) = &mut list[0].value else {
            panic!("fixture shape")
        };
        fields.push(Node {
            name: b"exe".to_vec(),
            value: value_string("ambiguous"),
        });
        let ambiguous = encoded(&doc).unwrap();
        assert!(matches!(
            plan_steam_shortcut(Some(&ambiguous), &spec, added.receipt()),
            Err(SteamShortcutError::InvalidDocument)
        ));
        let mut invalid = fixture.spec();
        invalid.wrapper = PathBuf::from("relative.exe");
        assert!(matches!(
            plan_steam_shortcut(None, &invalid, None),
            Err(SteamShortcutError::InvalidSpec)
        ));
    }
    #[test]
    fn steam_icon_fills_empty_only_and_preserves_user_icon_and_ownership(){
        use base64::Engine as _;let f=Fixture::new();let path=f.0.join("icon.png");std::fs::write(&path,base64::engine::general_purpose::STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC1lEQVR42mP8/x8AAwMCAO+a4xkAAAAASUVORK5CYII=").unwrap()).unwrap();
        let original=plan_steam_shortcut(None,&f.spec(),None).unwrap();let receipt=original.receipt().cloned();let filled=original.with_icon(&path).unwrap();assert!(filled.receipt()==receipt.as_ref());assert!(contains(filled.bytes(),path.to_str().unwrap().as_bytes()));
        let mut doc=parse(filled.bytes()).unwrap();let Value::Object(fields)=&mut entries(&mut doc).unwrap()[0].value else{panic!("fixture shape")};set(fields,"icon",value_string("user-selected.png")).unwrap();let custom=encoded(&doc).unwrap();let kept=plan_steam_shortcut(Some(&custom),&f.spec(),filled.receipt()).unwrap().with_icon(&path).unwrap();assert!(contains(kept.bytes(),b"user-selected.png"));
        std::fs::write(&path,b"not an image").unwrap();assert!(plan_steam_shortcut(None,&f.spec(),None).unwrap().with_icon(&path).is_err());
    }
}
