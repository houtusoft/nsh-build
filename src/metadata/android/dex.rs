//! 只读取独立 DEX 的类定义。运行时引用的其他类型不算重复类。
use sha1::{Digest, Sha1};

pub(super) fn classes(bytes: &[u8]) -> Option<Vec<&str>> {
    let word = |at: usize| -> Option<usize> {
        Some(u32::from_le_bytes(bytes.get(at..)?.first_chunk::<4>()?.to_owned()) as usize)
    };
    if !matches!(
        bytes.get(..8)?,
        b"dex\n035\0" | b"dex\n037\0" | b"dex\n038\0" | b"dex\n039\0" | b"dex\n040\0"
    ) || word(32)? != bytes.len()
        || word(36)? != 112
        || word(40)? != 0x12345678
        || bytes.get(12..32)? != &Sha1::digest(bytes.get(32..)?)[..]
    {
        return None;
    }
    // DEX 的 Adler-32 覆盖 SHA-1 字段及后续正文。
    let (mut a, mut b) = (1u32, 0u32);
    for byte in &bytes[12..] {
        a = (a + u32::from(*byte)) % 65521;
        b = (b + a) % 65521;
    }
    if word(8)? != ((b << 16) | a) as usize {
        return None;
    }
    let table = |at: usize, stride: usize| -> Option<&[u8]> {
        let count = word(at)?;
        let offset = word(at + 4)?;
        if offset < 112 || offset % 4 != 0 {
            return None;
        }
        bytes.get(offset..)?.get(..count.checked_mul(stride)?)
    };
    let strings = table(56, 4)?;
    let types = table(64, 4)?;
    let defs = table(96, 32)?;
    let index = |row: &[u8]| -> Option<usize> {
        Some(u32::from_le_bytes(*row.first_chunk::<4>()?) as usize)
    };
    let mut classes = Vec::new();
    for def in defs.as_chunks::<32>().0 {
        let ty = types.get(index(def)?.checked_mul(4)?..)?;
        let string = strings.get(index(ty)?.checked_mul(4)?..)?;
        let data = bytes.get(index(string)?..)?;
        // 字符串以 ULEB128 长度开头，正文使用 MUTF-8 并以零结尾。
        let start = data.iter().take(5).position(|byte| *byte < 128)? + 1;
        let data = &data[start..];
        let end = data.iter().position(|byte| *byte == 0)?;
        let class = std::str::from_utf8(&data[..end])
            .ok()?
            .strip_prefix('L')?
            .strip_suffix(';')?;
        if class.is_empty() {
            return None;
        }
        classes.push(class);
    }
    (!classes.is_empty()).then_some(classes)
}
