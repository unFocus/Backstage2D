//! Hostile Ogg files, made in code. The crate's own tests use this file too.

#![allow(dead_code)]

/// The CRC an Ogg page carries (polynomial 0x04c11db7, unreflected),
/// computed with its own field zeroed.
pub fn ogg_crc(page: &[u8]) -> u32 {
    let mut crc = 0u32;
    for (i, &b) in page.iter().enumerate() {
        let b = if (22..26).contains(&i) { 0 } else { b };
        crc ^= (b as u32) << 24;
        for _ in 0..8 {
            crc = if crc & 0x8000_0000 != 0 { (crc << 1) ^ 0x04c1_1db7 } else { crc << 1 };
        }
    }
    crc
}

/// Stereo Opus whose `packets` are one byte each, the least that stands
/// for the most sound: two empty 60 ms frames.
pub fn opus_bomb(packets: usize) -> Vec<u8> {
    const STEREO: &[u8] = include_bytes!("../fixtures/stereo.opus");
    // Its first two pages are the headers.
    let page_len = |at: usize| {
        let body = 27 + STEREO[at + 26] as usize;
        body + STEREO[at + 27..at + body].iter().map(|&s| s as usize).sum::<usize>()
    };
    let headers = page_len(0) + page_len(page_len(0));
    let mut file = STEREO[..headers].to_vec();
    let (mut left, mut sequence, mut granule) = (packets, 2u32, 0u64);
    while left > 0 {
        let count = left.min(255);
        left -= count;
        granule += count as u64 * 5760;
        let mut page = b"OggS\0".to_vec();
        page.push(if left == 0 { 4 } else { 0 });
        page.extend(granule.to_le_bytes());
        page.extend(&STEREO[14..18]);
        page.extend(sequence.to_le_bytes());
        page.extend([0; 4]);
        page.push(count as u8);
        page.extend(std::iter::repeat_n(1, count));
        // SILK, 60 ms, stereo, two frames.
        page.extend(std::iter::repeat_n(3 << 3 | 1 << 2 | 1, count));
        let crc = ogg_crc(&page);
        page[22..26].copy_from_slice(&crc.to_le_bytes());
        file.extend(page);
        sequence += 1;
    }
    file
}

/// A Vorbis file whose setup header has `books` codebooks of 31 dimensions,
/// each about 20 bytes long: 16 MB of numbers for each once unpacked.
pub fn vorbis_codebooks(books: usize) -> Vec<u8> {
    const VORBIS: &[u8] = include_bytes!("../fixtures/tone.ogg");
    let mut bits: Vec<bool> = Vec::new();
    let mut put = |value: u32, width: u32| bits.extend((0..width).map(|i| value >> i & 1 == 1));
    put(books as u32 - 1, 8);
    for _ in 0..books {
        put(0x564342, 24);
        put(31, 16);
        put(1 << 17, 24);
        // Ordered by length: every entry's is 17.
        put(1, 1);
        put(16, 5);
        put(1 << 17, 18);
        // Lookup type 1, one number of one bit.
        put(1, 4);
        put(0, 32);
        put(0, 32);
        put(0, 4);
        put(0, 1);
        put(0, 1);
    }
    let mut setup = b"\x05vorbis".to_vec();
    setup.extend(bits.chunks(8).map(|b| b.iter().rev().fold(0, |byte, &bit| byte << 1 | bit as u8)));

    // Its first page is the identification header.
    let mut file = VORBIS[..58].to_vec();
    let comment = b"\x03vorbis\0\0\0\0\0\0\0\0\x01";
    // The reader wants a packet of sound after the headers.
    for (sequence, packet) in [(1u32, &comment[..]), (2, &setup), (3, &[0; 8])] {
        let mut page = b"OggS\0\0".to_vec();
        page.extend([0; 8]);
        page.extend(&VORBIS[14..18]);
        page.extend(sequence.to_le_bytes());
        page.extend([0; 4]);
        page.push((packet.len() / 255 + 1) as u8);
        page.extend(std::iter::repeat_n(255, packet.len() / 255));
        page.push((packet.len() % 255) as u8);
        page.extend(packet);
        let crc = ogg_crc(&page);
        page[22..26].copy_from_slice(&crc.to_le_bytes());
        file.extend(page);
    }
    file
}
