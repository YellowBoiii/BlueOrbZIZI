// BLUEORB_GHOST3D_MESH — appended to `crates/zakuro-gpu/src/raster.rs` by enhancer.rs (it uses raster's private helpers).
//
// Mesh transfer for the co-op ghost: captures the vertex / index / texture bytes of a draw call (sender) and replays a
// draw with the bytes of ANOTHER player model (receiver): the bytes live at fake physical addresses that `Overlay`
// serves instead of guest memory, and the draw's registers are rewritten to point there.
pub(crate) mod ghost_mesh {
    use super::*;

    /// fake physical addresses (between VRAM and FCRAM, `translate` leaves them alone), 1 MB per replayed draw
    pub const FAKE_BASE: u32 = 0x1A00_0000;
    /// BLUEORB_SKIN_V1: 8 MB for each player drawn with a model of his own (vertices, then textures from 2 MB on), above
    /// everything the console can address, physical or virtual
    pub const SKIN_BASE: u32 = 0x4000_0000;
    pub const SKIN_BLOCK: u32 = 0x0080_0000;
    pub const FAKE_END: u32 = FAKE_BASE + MAX_DRAWS as u32 * DRAW_BLOCK;
    /// the local player and every ghost
    pub const SKIN_END: u32 = SKIN_BASE + (crate::ghost::MAX_GHOSTS as u32 + 1) * SKIN_BLOCK;
    pub const DRAW_BLOCK: u32 = 0x0010_0000;
    pub const MAX_DRAWS: usize = 32; // BLUEORB_FOUR_V1: room for 2 different foreign models

    /// register ranges (first, end) taken from the remote draw: textures, texture combiners and blending, the vertex
    /// attribute layout, the vertex shader's input map. Framebuffers, viewport, scissor, depth buffer, lighting stay local.
    pub const REMOTE_RANGES: [(usize, usize); 6] = [(0x080, 0x0A0), (0x0C0, 0x108), (0x140, 0x150), (0x1C0, 0x1D8), (0x200, 0x238), (0x2B0, 0x2BD)];

    /// what a draw reads from memory
    #[derive(Clone, Debug, PartialEq)]
    pub struct Piece {
        /// 0 = vertex array of loader `idx`, 1 = index array, 2 = texture of unit `idx`
        pub kind: u8,
        pub idx: u8,
        pub bytes: Vec<u8>,
    }

    fn fake(addr: u32) -> bool {
        (FAKE_BASE..FAKE_END).contains(&addr) || (SKIN_BASE..SKIN_END).contains(&addr)
    }

    fn read_bytes<M: GpuMemory>(memory: &mut M, addr: u32, len: usize) -> Vec<u8> {
        match memory.slice(addr, len) {
            Some(s) => s.to_vec(),
            None => {
                let mut v = vec![0u8; len];
                memory.read(addr, &mut v);
                v
            }
        }
    }

    /// a hash of the first vertices of every vertex array of a draw: tells two models apart that have the same sizes
    pub fn vertex_hash<M: GpuMemory>(registers: &[u32], memory: &mut M, _indexed: bool) -> u32 {
        let base = loc_register(registers, REG_ATTRIBUTE_BASE);
        let mut h: u32 = 0x811C_9DC5;
        for loader in read_loaders(registers).iter() {
            if loader.component_count == 0 || loader.stride == 0 {
                continue;
            }
            let addr = memory.translate(base + loader.offset);
            for b in read_bytes(memory, addr, loader.stride as usize * 8) {
                h = (h ^ b as u32).wrapping_mul(0x0100_0193);
            }
        }
        h
    }

    /// the vertex / index / texture bytes a draw reads, None when something looks wrong (too big, unreadable)
    pub fn capture<M: GpuMemory>(registers: &[u32], memory: &mut M, indexed: bool) -> Option<Vec<Piece>> {
        let mut pieces = Vec::new();
        let count = registers[REG_VERTEX_COUNT] as usize;
        if count == 0 || count > 0x1_0000 {
            return None;
        }
        let base = loc_register(registers, REG_ATTRIBUTE_BASE);
        let max_vertex;
        if indexed {
            let cfg = registers[REG_INDEX_ARRAY];
            let short = cfg & 0x8000_0000 != 0;
            let addr = memory.translate(base + (cfg & 0x0FFF_FFFF));
            let bytes = read_bytes(memory, addr, count * if short { 2 } else { 1 });
            max_vertex = if short {
                bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]]) as usize).max().unwrap_or(0)
            } else {
                bytes.iter().map(|b| *b as usize).max().unwrap_or(0)
            };
            pieces.push(Piece { kind: 1, idx: 0, bytes });
        } else {
            max_vertex = registers[REG_VERTEX_OFFSET] as usize + count - 1;
        }
        for (i, loader) in read_loaders(registers).iter().enumerate() {
            if loader.component_count == 0 || loader.stride == 0 {
                continue;
            }
            let len = (max_vertex + 1) * loader.stride as usize;
            if len > 0x8_0000 {
                return None;
            }
            let addr = memory.translate(base + loader.offset);
            pieces.push(Piece { kind: 0, idx: i as u8, bytes: read_bytes(memory, addr, len) });
        }
        for unit in 0..3 {
            if registers[REG_TEXTURE_CONFIG] & (1 << unit) == 0 {
                continue;
            }
            let tb = TEXTURE_UNIT_BASES[unit];
            let dims = registers[tb + 1];
            let (height, width) = (dims & 0x7FF, (dims >> 16) & 0x7FF);
            let address = loc_register(registers, tb + 4);
            if width == 0 || height == 0 || address == 0 {
                continue;
            }
            let fmt_reg = if unit == 0 { tb + 13 } else { tb + 5 };
            let format = TextureFormat::from_raw(registers[fmt_reg]);
            let size = texture_bytes(format, width, height, level_count(registers, tb, width, height));
            if size > 0x8_0000 {
                return None;
            }
            pieces.push(Piece { kind: 2, idx: unit as u8, bytes: read_bytes(memory, memory.translate(address), size) });
        }
        Some(pieces)
    }

    /// how the vertices of a hero draw are laid out: bytes, stride, where the bone indices and weights are and how many (0 = rigid)
    pub fn hero_layout<'a>(regs: &[(u16, u32)], pieces: &'a [Piece]) -> Option<(&'a [u8], usize, usize, usize, usize)> {
        let get = |r: usize| regs.iter().find(|(x, _)| *x as usize == r).map(|(_, v)| *v);
        let formats = get(REG_ATTRIBUTE_BASE + 1)? as u64 | (get(REG_ATTRIBUTE_BASE + 2)? as u64) << 32;
        let last = get(REG_ATTRIBUTE_LOADER + 2)?;
        let components = get(REG_ATTRIBUTE_LOADER + 1)? as u64 | ((last & 0xFFFF) as u64) << 32;
        let (stride, count) = ((last >> 16 & 0xFF) as usize, (last >> 28) as usize);
        let vertices = pieces.iter().find(|p| p.kind == 0 && p.idx == 0)?;
        let mut at = 0usize;
        let mut found = Vec::new();
        for i in 0..count.min(12) {
            let c = (components >> (4 * i) & 0xF) as usize;
            if c >= 12 {
                at = at.next_multiple_of(4) + 4 * (c - 11);
                continue;
            }
            let (kind, n) = ((formats >> (4 * c) & 3) as usize, (formats >> (4 * c + 2) & 3) as usize + 1);
            let size = [1, 1, 2, 4][kind];
            at = at.next_multiple_of(size);
            found.push((kind, n, at));
            at += size * n;
        }
        // position, normal, texture coordinates as floats, then bytes: bones, weights
        if stride < 32 || at > stride || found.len() < 3 || found[0] != (3, 3, 0) || found[1] != (3, 3, 12) || found[2] != (3, 2, 24) {
            return None;
        }
        match found[3..] {
            [] => Some((&vertices.bytes, stride, 0, 0, 0)),
            [(1, n, bones), (1, k, weights)] if n == k => Some((&vertices.bytes, stride, bones, weights, n)),
            _ => None,
        }
    }

    /// the vertex numbers a captured draw uses
    pub fn used_vertices(regs: &[(u16, u32)], pieces: &[Piece]) -> Vec<usize> {
        let short = regs.iter().any(|(r, v)| *r as usize == REG_INDEX_ARRAY && v & 0x8000_0000 != 0);
        match pieces.iter().find(|p| p.kind == 1) {
            Some(p) if short => p.bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]]) as usize).collect(),
            Some(p) => p.bytes.iter().map(|b| *b as usize).collect(),
            None => Vec::new(),
        }
    }

    /// the replayed draw: the register values to write over the local ones (pointers rewritten to the fake block `slot`)
    /// and the pieces placed in that block as (fake address, bytes)
    pub fn relocate(remote: &[(u16, u32)], pieces: &[Piece], slot: usize) -> (Vec<(usize, u32)>, Vec<(u32, Vec<u8>)>) {
        let mut regs: Vec<(usize, u32)> = remote.iter().map(|(r, v)| (*r as usize, *v)).collect();
        let block = FAKE_BASE + slot as u32 * DRAW_BLOCK;
        let mut set = |regs: &mut Vec<(usize, u32)>, reg: usize, f: &dyn Fn(u32) -> u32| {
            match regs.iter_mut().find(|(r, _)| *r == reg) {
                Some(e) => e.1 = f(e.1),
                None => regs.push((reg, f(0))),
            }
        };
        // the attribute base points at the block, every array is addressed from it
        set(&mut regs, REG_ATTRIBUTE_BASE, &|old| (old & 0xF000_0000) | (block >> 3));
        let mut cursor = 0u32;
        let mut placed = Vec::new();
        for p in pieces {
            cursor = cursor.next_multiple_of(0x100);
            let at = cursor;
            cursor += p.bytes.len() as u32;
            match p.kind {
                0 => {
                    let reg = REG_ATTRIBUTE_LOADER + p.idx as usize * REG_ATTRIBUTE_LOADER_STRIDE;
                    set(&mut regs, reg, &|old| (old & 0xF000_0000) | at);
                }
                1 => set(&mut regs, REG_INDEX_ARRAY, &|old| (old & 0xF000_0000) | at),
                _ => {
                    let reg = TEXTURE_UNIT_BASES[p.idx as usize] + 4;
                    let fake = block + at;
                    set(&mut regs, reg, &|old| (old & 0xF000_0000) | (fake >> 3));
                }
            }
            placed.push((block + at, p.bytes.clone()));
        }
        (regs, placed)
    }

    /// guest memory with the bytes of another player's model at fake addresses
    pub struct Overlay<'a, M: GpuMemory> {
        pub inner: &'a mut M,
        pub blocks: Arc<Vec<(u32, Arc<Vec<u8>>, u64)>>,
    }

    impl<M: GpuMemory> Overlay<'_, M> {
        fn find(&self, addr: u32, len: usize) -> Option<(&[u8], u64)> {
            if !fake(addr) {
                return None;
            }
            self.blocks.iter().find_map(|(start, bytes, epoch)| {
                let off = addr.checked_sub(*start)? as usize;
                (off < bytes.len() || (off == 0 && len == 0)).then(|| (&bytes[off..bytes.len().min(off + len)], *epoch))
            })
        }
        fn epoch_of(&self, addr: u32) -> Option<u64> {
            self.blocks.iter().find(|(start, bytes, _)| addr >= *start && addr < *start + bytes.len() as u32).map(|b| b.2)
        }
    }

    impl<M: GpuMemory> GpuMemory for Overlay<'_, M> {
        fn read(&mut self, addr: u32, out: &mut [u8]) {
            if fake(addr) {
                out.fill(0);
                if let Some((bytes, _)) = self.find(addr, out.len()) {
                    out[..bytes.len()].copy_from_slice(bytes);
                }
            } else {
                self.inner.read(addr, out);
            }
        }
        fn write(&mut self, addr: u32, data: &[u8]) {
            if !fake(addr) {
                self.inner.write(addr, data);
            }
        }
        fn slice(&mut self, addr: u32, len: usize) -> Option<&[u8]> {
            if fake(addr) {
                return self.find(addr, len).map(|(b, _)| b).filter(|b| b.len() == len);
            }
            self.inner.slice(addr, len)
        }
        fn slice_mut(&mut self, addr: u32, len: usize) -> Option<&mut [u8]> {
            if fake(addr) {
                return None;
            }
            self.inner.slice_mut(addr, len)
        }
        fn read_u32(&mut self, addr: u32) -> u32 {
            if fake(addr) {
                let mut b = [0u8; 4];
                self.read(addr, &mut b);
                return u32::from_le_bytes(b);
            }
            self.inner.read_u32(addr)
        }
        fn translate(&self, paddr: u32) -> u32 {
            if fake(paddr) {
                paddr
            } else {
                self.inner.translate(paddr)
            }
        }
        fn guard(&mut self, addr: u32, len: u32) {
            if !fake(addr) {
                self.inner.guard(addr, len);
            }
        }
        fn guard_writes(&mut self, addr: u32, len: u32) {
            if !fake(addr) {
                self.inner.guard_writes(addr, len);
            }
        }
        fn writes(&self) -> Option<u64> {
            self.inner.writes()
        }
        fn watch(&mut self, addr: u32, len: u32) -> Option<u64> {
            if fake(addr) {
                return self.epoch_of(addr);
            }
            self.inner.watch(addr, len)
        }
        fn unchanged(&mut self, addr: u32, len: u32, watch: u64) -> bool {
            if fake(addr) {
                return self.epoch_of(addr) == Some(watch);
            }
            self.inner.unchanged(addr, len, watch)
        }
    }
}
