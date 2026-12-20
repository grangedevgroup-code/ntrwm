//! Reads the maker, model and serial number of a screen from its EDID block.

use smithay::reexports::drm::control::{Device as ControlDevice, connector};

const HEADER: [u8; 8] = [0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00];
const BASE_BLOCK_BYTES: usize = 128;
const MAKER_AT: usize = 8;
const PRODUCT_AT: usize = 10;
const SERIAL_NUMBER_AT: usize = 12;
/// Bytes of zero that start a descriptor holding text instead of a timing.
const DISPLAY_DESCRIPTOR_PREFIX: [u8; 3] = [0, 0, 0];
const TAG_AT: usize = 3;
const LETTERS_IN_ALPHABET: u16 = 26;
const DESCRIPTOR_STARTS: [usize; 4] = [54, 72, 90, 108];
const DESCRIPTOR_BYTES: usize = 18;
const NAME_TAG: u8 = 0xFC;
const SERIAL_TAG: u8 = 0xFF;
/// Free text, where laptop panels put their part number last.
const TEXT_TAG: u8 = 0xFE;
const TEXT_START: usize = 5;

/// Full names of common screen makers by their three-letter code.
const MAKERS: &[(&str, &str)] = &[
    ("ACI", "ASUS"),
    ("ACR", "Acer"),
    ("AOC", "AOC"),
    ("AUO", "AU Optronics"),
    ("BNQ", "BenQ"),
    ("BOE", "BOE"),
    ("CMN", "Chimei Innolux"),
    ("DEL", "Dell"),
    ("ENC", "Eizo"),
    ("GSM", "LG Electronics"),
    ("HWP", "HP"),
    ("IVM", "Iiyama"),
    ("LEN", "Lenovo"),
    ("LGD", "LG Display"),
    ("MSI", "MSI"),
    ("NEC", "NEC"),
    ("PHL", "Philips"),
    ("SAM", "Samsung"),
    ("SDC", "Samsung Display"),
    ("SHP", "Sharp"),
    ("SNY", "Sony"),
    ("VSC", "ViewSonic"),
];

/// What a screen says about itself.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScreenIdentity {
    pub make: Option<String>,
    pub model: Option<String>,
    pub serial: Option<String>,
}

/// Reads the EDID property of a connector and returns what it says.
pub fn for_connector(device: &impl ControlDevice, connector: connector::Handle) -> Option<ScreenIdentity> {
    let properties = device.get_properties(connector).ok()?;
    let (info, value) = properties.into_iter().find_map(|(handle, value)| {
        let info = device.get_property(handle).ok()?;
        (info.name().to_str() == Ok("EDID")).then_some((info, value))
    })?;
    let blob = info.value_type().convert_value(value).as_blob()?;
    parse(&device.get_property_blob(blob).ok()?)
}

/// Returns what an EDID block says about the screen, or None for other data.
pub fn parse(edid: &[u8]) -> Option<ScreenIdentity> {
    if edid.len() < BASE_BLOCK_BYTES || edid[..HEADER.len()] != HEADER {
        return None;
    }
    let bytes = |start: usize| edid[start..].iter().copied();
    let code = maker_code(u16::from_be_bytes(array(bytes(MAKER_AT))));
    let product = u16::from_le_bytes(array(bytes(PRODUCT_AT)));
    let serial_number = u32::from_le_bytes(array(bytes(SERIAL_NUMBER_AT)));
    let make = code.map(|code| maker_name(&code).map_or(code.clone(), str::to_owned));
    let panel_part = || descriptor_texts(edid, TEXT_TAG).next_back();
    let product_code = || (product != 0).then(|| format!("{product:04X}"));
    let model = descriptor_text(edid, NAME_TAG).or_else(panel_part).or_else(product_code);
    let serial = descriptor_text(edid, SERIAL_TAG).or_else(|| (serial_number != 0).then(|| serial_number.to_string()));
    Some(ScreenIdentity { make, model, serial })
}

/// Takes the first bytes of a sequence as a fixed-size array.
fn array<const N: usize>(mut bytes: impl Iterator<Item = u8>) -> [u8; N] {
    std::array::from_fn(|_| bytes.next().unwrap_or_default())
}

fn maker_name(code: &str) -> Option<&'static str> {
    MAKERS.iter().find(|(known, _)| *known == code).map(|(_, name)| *name)
}

/// Turns the packed maker code into its three capital letters.
fn maker_code(packed: u16) -> Option<String> {
    const LETTER_BITS: u16 = 5;
    const LETTER_MASK: u16 = 0b1_1111;
    let letter = |place: u16| {
        let value = (packed >> (place * LETTER_BITS)) & LETTER_MASK;
        (1..=LETTERS_IN_ALPHABET)
            .contains(&value)
            .then(|| char::from(b'A' + value as u8 - 1))
    };
    [2, 1, 0].into_iter().map(letter).collect()
}

/// Returns the text of the first display descriptor with a tag.
fn descriptor_text(edid: &[u8], tag: u8) -> Option<String> {
    descriptor_texts(edid, tag).next()
}

/// Returns the texts of the display descriptors with a tag, in order.
fn descriptor_texts(edid: &[u8], tag: u8) -> impl DoubleEndedIterator<Item = String> + '_ {
    DESCRIPTOR_STARTS.iter().filter_map(move |start| {
        let descriptor = &edid[*start..start + DESCRIPTOR_BYTES];
        if descriptor[..DISPLAY_DESCRIPTOR_PREFIX.len()] != DISPLAY_DESCRIPTOR_PREFIX || descriptor[TAG_AT] != tag {
            return None;
        }
        let bytes = &descriptor[TEXT_START..];
        let end = bytes.iter().position(|byte| *byte == b'\n').unwrap_or(bytes.len());
        let printable = bytes[..end].iter().filter(|byte| byte.is_ascii_graphic() || **byte == b' ');
        let text: String = printable.map(|byte| char::from(*byte)).collect();
        let text = text.trim();
        (!text.is_empty()).then(|| text.to_owned())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Returns a base block from a Dell screen with only numbers in it.
    fn edid() -> Vec<u8> {
        const DELL: u16 = 0x10AC;
        const PRODUCT: u16 = 0xA0B1;
        const SERIAL_NUMBER: u32 = 1234;
        let mut edid = vec![0; BASE_BLOCK_BYTES];
        edid[..HEADER.len()].copy_from_slice(&HEADER);
        edid[MAKER_AT..PRODUCT_AT].copy_from_slice(&DELL.to_be_bytes());
        edid[PRODUCT_AT..SERIAL_NUMBER_AT].copy_from_slice(&PRODUCT.to_le_bytes());
        edid[SERIAL_NUMBER_AT..SERIAL_NUMBER_AT + size_of::<u32>()].copy_from_slice(&SERIAL_NUMBER.to_le_bytes());
        edid
    }

    fn with_text(mut edid: Vec<u8>, start: usize, tag: u8, text: &str) -> Vec<u8> {
        edid[start + TAG_AT] = tag;
        let field = &mut edid[start + TEXT_START..start + DESCRIPTOR_BYTES];
        field.fill(b' ');
        field[..text.len()].copy_from_slice(text.as_bytes());
        if text.len() < field.len() {
            field[text.len()] = b'\n';
        }
        edid
    }

    #[test]
    fn names_come_from_the_descriptors() {
        let [_, second, third, _] = DESCRIPTOR_STARTS;
        let edid = with_text(with_text(edid(), second, NAME_TAG, "U2415"), third, SERIAL_TAG, "7MT01X");
        let identity = parse(&edid).unwrap();
        assert_eq!(identity.make.as_deref(), Some("Dell"));
        assert_eq!(identity.model.as_deref(), Some("U2415"));
        assert_eq!(identity.serial.as_deref(), Some("7MT01X"));
    }

    #[test]
    fn laptop_panels_are_named_by_their_last_free_text() {
        let [_, _, third, fourth] = DESCRIPTOR_STARTS;
        let edid = with_text(with_text(edid(), third, TEXT_TAG, "CMN"), fourth, TEXT_TAG, "N156HGA-EA3");
        assert_eq!(parse(&edid).unwrap().model.as_deref(), Some("N156HGA-EA3"));
    }

    #[test]
    fn numbers_stand_in_when_there_is_no_text() {
        let identity = parse(&edid()).unwrap();
        assert_eq!(identity.model.as_deref(), Some("A0B1"));
        assert_eq!(identity.serial.as_deref(), Some("1234"));
    }

    #[test]
    fn unknown_makers_keep_their_code() {
        let mut edid = edid();
        const UNLISTED_MAKER: u16 = 0x5A5A;
        edid[MAKER_AT..PRODUCT_AT].copy_from_slice(&UNLISTED_MAKER.to_be_bytes());
        assert_eq!(parse(&edid).unwrap().make.as_deref(), Some("VRZ"));
    }

    #[test]
    fn other_data_is_not_an_edid() {
        assert_eq!(parse(&[0; 200]), None);
        assert_eq!(parse(&HEADER), None);
    }
}
