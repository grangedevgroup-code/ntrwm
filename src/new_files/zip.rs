//! Writes ZIP archives without compression, which is all that small new documents need.

const VERSION: u16 = 20;
const LOCAL_HEADER: u32 = 0x0403_4b50;
const DIRECTORY_HEADER: u32 = 0x0201_4b50;
const DIRECTORY_END: u32 = 0x0605_4b50;
/// January 1, 1980, the first day the format knows.
const FIRST_DAY: u16 = 0x0021;

#[derive(Default)]
pub struct Archive {
    bytes: Vec<u8>,
    directory: Vec<u8>,
    count: u16,
}

fn put_u16(target: &mut Vec<u8>, values: &[u16]) {
    target.extend(values.iter().flat_map(|value| value.to_le_bytes()));
}

fn put_u32(target: &mut Vec<u8>, values: &[u32]) {
    target.extend(values.iter().flat_map(|value| value.to_le_bytes()));
}

/// Writes the fields that both headers of a file have in common.
fn put_details(target: &mut Vec<u8>, name: &str, content: &[u8]) {
    let length = content.len() as u32;
    put_u16(target, &[VERSION, 0, 0, 0, FIRST_DAY]);
    put_u32(target, &[crc32fast::hash(content), length, length]);
    put_u16(target, &[name.len() as u16, 0]);
}

impl Archive {
    pub fn add(mut self, name: &str, content: &str) -> Self {
        let offset = self.bytes.len() as u32;
        put_u32(&mut self.bytes, &[LOCAL_HEADER]);
        put_details(&mut self.bytes, name, content.as_bytes());
        self.bytes.extend(name.bytes().chain(content.bytes()));

        put_u32(&mut self.directory, &[DIRECTORY_HEADER]);
        put_u16(&mut self.directory, &[VERSION]);
        put_details(&mut self.directory, name, content.as_bytes());
        put_u16(&mut self.directory, &[0, 0, 0]);
        put_u32(&mut self.directory, &[0, offset]);
        self.directory.extend(name.bytes());
        self.count += 1;
        self
    }

    pub fn finish(mut self) -> Vec<u8> {
        let start = self.bytes.len() as u32;
        let length = self.directory.len() as u32;
        self.bytes.append(&mut self.directory);
        put_u32(&mut self.bytes, &[DIRECTORY_END]);
        put_u16(&mut self.bytes, &[0, 0, self.count, self.count]);
        put_u32(&mut self.bytes, &[length, start]);
        put_u16(&mut self.bytes, &[0]);
        self.bytes
    }
}
