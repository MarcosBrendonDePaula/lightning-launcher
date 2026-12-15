//! Leitor do manifesto binário de builds da Epic (formato documentado pelo projeto Legendary).

use flate2::read::ZlibDecoder;
use std::io::Read;

const MANIFEST_MAGIC: u32 = 0x44BEC00C;
const CHUNK_MAGIC: u32 = 0xB1FE3AA2;

pub type Guid = [u32; 4];

#[allow(dead_code)]
pub struct Manifest {
    pub feature_level: u32,
    pub app_name: String,
    pub build_version: String,
    pub launch_exe: String,
    pub launch_command: String,
    /// Instalador de pré-requisitos (DirectX, VC++), quando o jogo pede um.
    pub prereq_name: String,
    pub prereq_path: String,
    pub prereq_args: String,
    pub chunks: Vec<ChunkInfo>,
    pub files: Vec<FileEntry>,
}

#[allow(dead_code)]
pub struct ChunkInfo {
    pub guid: Guid,
    pub hash: u64,
    pub group: u8,
    pub window_size: u32,
    pub file_size: i64,
}

pub struct FileEntry {
    pub name: String,
    /// SHA-1 do arquivo completo, para verificar e reparar a instalação.
    pub sha1: [u8; 20],
    pub parts: Vec<ChunkPart>,
}

impl FileEntry {
    pub fn size(&self) -> u64 {
        self.parts.iter().map(|p| p.size as u64).sum()
    }
}

#[derive(Clone, PartialEq)]
pub struct ChunkPart {
    pub guid: Guid,
    pub offset: u32,
    pub size: u32,
}

impl Manifest {
    fn chunk_dir(&self) -> &'static str {
        match self.feature_level {
            l if l >= 15 => "ChunksV4",
            l if l >= 6 => "ChunksV3",
            l if l >= 3 => "ChunksV2",
            _ => "Chunks",
        }
    }

    pub fn chunk_path(&self, c: &ChunkInfo) -> String {
        format!(
            "{}/{:02}/{:016X}_{:08X}{:08X}{:08X}{:08X}.chunk",
            self.chunk_dir(),
            c.group,
            c.hash,
            c.guid[0],
            c.guid[1],
            c.guid[2],
            c.guid[3]
        )
    }

    pub fn install_size(&self) -> u64 {
        self.files.iter().map(FileEntry::size).sum()
    }

    pub fn download_size(&self) -> u64 {
        self.chunks.iter().map(|c| c.file_size.max(0) as u64).sum()
    }
}

struct Reader<'a> {
    b: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let s = self.b.get(self.pos..self.pos + n).ok_or("manifesto truncado")?;
        self.pos += n;
        Ok(s)
    }
    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }
    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn i32(&mut self) -> Result<i32, String> {
        Ok(self.u32()? as i32)
    }
    fn u64(&mut self) -> Result<u64, String> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn guid(&mut self) -> Result<Guid, String> {
        Ok([self.u32()?, self.u32()?, self.u32()?, self.u32()?])
    }
    /// FString do Unreal: tamanho com sinal; negativo = UTF-16.
    fn fstring(&mut self) -> Result<String, String> {
        let len = self.i32()?;
        let s = if len < 0 {
            let raw = self.take((-len) as usize * 2)?;
            let w: Vec<u16> = raw.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
            String::from_utf16_lossy(&w)
        } else {
            String::from_utf8_lossy(self.take(len as usize)?).into_owned()
        };
        Ok(s.trim_end_matches('\0').to_owned())
    }
}

fn inflate(data: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    ZlibDecoder::new(data).read_to_end(&mut out).map_err(|e| format!("zlib: {e}"))?;
    Ok(out)
}

pub fn parse(raw: &[u8]) -> Result<Manifest, String> {
    // Jogos mais antigos ainda usam o manifesto em JSON.
    let text_start = raw.strip_prefix(b"\xef\xbb\xbf").unwrap_or(raw);
    if text_start.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'{') {
        return parse_json(text_start);
    }
    let mut h = Reader { b: raw, pos: 0 };
    if h.u32()? != MANIFEST_MAGIC {
        return Err("formato de manifesto desconhecido".into());
    }
    let header_size = h.u32()? as usize;
    let _size_uncompressed = h.u32()?;
    let _size_compressed = h.u32()?;
    h.take(20)?; // sha1
    let stored_as = h.u8()?;
    let body = &raw[header_size..];
    let body = if stored_as & 1 != 0 { inflate(body)? } else { body.to_vec() };
    let mut r = Reader { b: &body, pos: 0 };

    // Metadados
    let start = r.pos;
    let meta_size = r.u32()? as usize;
    let data_version = r.u8()?;
    let feature_level = r.u32()?;
    let _is_file_data = r.u8()?;
    let _app_id = r.u32()?;
    let app_name = r.fstring()?;
    let build_version = r.fstring()?;
    let launch_exe = r.fstring()?;
    let launch_command = r.fstring()?;
    let n = r.u32()?;
    for _ in 0..n {
        r.fstring()?;
    }
    let prereq_name = r.fstring()?;
    let prereq_path = r.fstring()?;
    let prereq_args = r.fstring()?;
    let _ = data_version;
    r.pos = start + meta_size;

    // Lista de chunks (colunas)
    let start = r.pos;
    let size = r.u32()? as usize;
    let _ver = r.u8()?;
    let count = r.u32()? as usize;
    let guids = (0..count).map(|_| r.guid()).collect::<Result<Vec<_>, _>>()?;
    let hashes = (0..count).map(|_| r.u64()).collect::<Result<Vec<_>, _>>()?;
    r.take(20 * count)?; // sha1
    let groups = (0..count).map(|_| r.u8()).collect::<Result<Vec<_>, _>>()?;
    let windows = (0..count).map(|_| r.u32()).collect::<Result<Vec<_>, _>>()?;
    let sizes = (0..count).map(|_| r.u64().map(|v| v as i64)).collect::<Result<Vec<_>, _>>()?;
    let chunks = (0..count)
        .map(|i| ChunkInfo { guid: guids[i], hash: hashes[i], group: groups[i], window_size: windows[i], file_size: sizes[i] })
        .collect();
    r.pos = start + size;

    // Lista de arquivos (colunas)
    let count = {
        let _size = r.u32()?;
        let _ver = r.u8()?;
        r.u32()? as usize
    };
    let names = (0..count).map(|_| r.fstring()).collect::<Result<Vec<_>, _>>()?;
    for _ in 0..count {
        r.fstring()?; // symlink
    }
    let sha1s: Vec<[u8; 20]> = (0..count).map(|_| r.take(20).map(|b| b.try_into().unwrap())).collect::<Result<_, _>>()?;
    r.take(count)?; // flags
    for _ in 0..count {
        let n = r.u32()?;
        for _ in 0..n {
            r.fstring()?; // install tags
        }
    }
    let mut files = Vec::with_capacity(count);
    for (name, sha1) in names.into_iter().zip(sha1s) {
        let n = r.u32()?;
        let mut parts = Vec::with_capacity(n as usize);
        for _ in 0..n {
            let p0 = r.pos;
            let psize = r.u32()? as usize;
            let guid = r.guid()?;
            let offset = r.u32()?;
            let size = r.u32()?;
            r.pos = p0 + psize;
            parts.push(ChunkPart { guid, offset, size });
        }
        files.push(FileEntry { name, sha1, parts });
    }

    Ok(Manifest { feature_level, app_name, build_version, launch_exe, launch_command, prereq_name, prereq_path, prereq_args, chunks, files })
}

// ---------- Manifesto em JSON (formato antigo) ----------
//
// Os números vêm como "blobs": cada byte escrito com 3 dígitos decimais, em little-endian
// ("016000000" = 16). GUIDs vêm como 32 caracteres hexadecimais.

fn blob_bytes(s: &str) -> Result<Vec<u8>, String> {
    if s.len() % 3 != 0 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("número inválido no manifesto: {s}"));
    }
    s.as_bytes().chunks(3).map(|c| std::str::from_utf8(c).unwrap().parse::<u16>().map(|v| v as u8).map_err(|e| e.to_string())).collect()
}

fn blob_u64(v: &serde_json::Value) -> Result<u64, String> {
    let bytes = blob_bytes(v.as_str().ok_or("campo numérico ausente no manifesto")?)?;
    Ok(bytes.iter().take(8).enumerate().fold(0u64, |acc, (i, b)| acc | (*b as u64) << (8 * i)))
}

fn json_guid(s: &str) -> Result<Guid, String> {
    if s.len() != 32 {
        return Err(format!("GUID inválido no manifesto: {s}"));
    }
    let part = |i: usize| u32::from_str_radix(&s[i * 8..i * 8 + 8], 16).map_err(|e| e.to_string());
    Ok([part(0)?, part(1)?, part(2)?, part(3)?])
}

fn parse_json(raw: &[u8]) -> Result<Manifest, String> {
    use serde_json::Value;
    let j: Value = serde_json::from_slice(raw).map_err(|e| format!("manifesto JSON inválido: {e}"))?;
    let text = |k: &str| j[k].as_str().unwrap_or_default().to_string();
    let feature_level = blob_u64(&j["ManifestFileVersion"]).unwrap_or(0) as u32;

    let map = |k: &str| j[k].as_object().cloned().unwrap_or_default();
    let (hashes, groups, sizes) = (map("ChunkHashList"), map("DataGroupList"), map("ChunkFilesizeList"));
    let mut chunks = Vec::with_capacity(hashes.len());
    for (guid, hash) in &hashes {
        chunks.push(ChunkInfo {
            guid: json_guid(guid)?,
            hash: blob_u64(hash)?,
            group: groups.get(guid).map(blob_u64).transpose()?.unwrap_or(0) as u8,
            window_size: 1024 * 1024,
            file_size: sizes.get(guid).map(blob_u64).transpose()?.unwrap_or(0) as i64,
        });
    }

    let mut files = Vec::new();
    for f in j["FileManifestList"].as_array().ok_or("manifesto JSON sem lista de arquivos")? {
        let hash = blob_bytes(f["FileHash"].as_str().unwrap_or_default())?;
        let mut sha1 = [0u8; 20];
        sha1[..hash.len().min(20)].copy_from_slice(&hash[..hash.len().min(20)]);
        let mut parts = Vec::new();
        for p in f["FileChunkParts"].as_array().into_iter().flatten() {
            parts.push(ChunkPart {
                guid: json_guid(p["Guid"].as_str().unwrap_or_default())?,
                offset: blob_u64(&p["Offset"])? as u32,
                size: blob_u64(&p["Size"])? as u32,
            });
        }
        files.push(FileEntry { name: f["Filename"].as_str().unwrap_or_default().to_string(), sha1, parts });
    }

    Ok(Manifest {
        feature_level,
        app_name: text("AppNameString"),
        build_version: text("BuildVersionString"),
        launch_exe: text("LaunchExeString"),
        launch_command: text("LaunchCommand"),
        prereq_name: text("PrereqName"),
        prereq_path: text("PrereqPath"),
        prereq_args: text("PrereqArgs"),
        chunks,
        files,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_blobs_and_guids() {
        assert_eq!(blob_u64(&serde_json::json!("016000000")).unwrap(), 16);
        assert_eq!(blob_u64(&serde_json::json!("000001000000")).unwrap(), 256);
        assert_eq!(json_guid("0000000100000002000000030000000A").unwrap(), [1, 2, 3, 10]);
        assert!(blob_bytes("12").is_err());
    }

    #[test]
    fn parses_json_manifest() {
        let raw = br#"{
            "ManifestFileVersion": "013000000000",
            "AppNameString": "Velho", "BuildVersionString": "1.0", "LaunchExeString": "Game.exe", "LaunchCommand": "",
            "FileManifestList": [{
                "Filename": "Game.exe", "FileHash": "001002003004005006007008009010011012013014015016017018019020",
                "FileChunkParts": [{"Guid": "0000000100000002000000030000000A", "Offset": "000000000000", "Size": "016000000000"}]
            }],
            "ChunkHashList": {"0000000100000002000000030000000A": "255000000000000000000000"},
            "DataGroupList": {"0000000100000002000000030000000A": "007000000000"},
            "ChunkFilesizeList": {"0000000100000002000000030000000A": "100000000000000000000000"}
        }"#;
        let m = parse(raw).unwrap();
        assert_eq!((m.app_name.as_str(), m.launch_exe.as_str(), m.feature_level), ("Velho", "Game.exe", 13));
        assert_eq!(m.files[0].size(), 16);
        assert_eq!(m.files[0].sha1[0], 1);
        assert_eq!((m.chunks[0].group, m.chunks[0].hash, m.chunks[0].file_size), (7, 255, 100));
        assert_eq!(m.chunk_path(&m.chunks[0]), "ChunksV3/07/00000000000000FF_0000000100000002000000030000000A.chunk");
    }
}

/// Desembrulha um arquivo .chunk baixado do CDN e devolve os dados crus.
pub fn decode_chunk(raw: &[u8]) -> Result<Vec<u8>, String> {
    let mut r = Reader { b: raw, pos: 0 };
    if r.u32()? != CHUNK_MAGIC {
        return Err("chunk inválido".into());
    }
    let _version = r.u32()?;
    let header_size = r.u32()? as usize;
    let compressed = r.u32()? as usize;
    r.guid()?;
    r.u64()?;
    let stored_as = r.u8()?;
    let data = raw.get(header_size..header_size + compressed).ok_or("chunk truncado")?;
    if stored_as & 1 != 0 {
        inflate(data)
    } else {
        Ok(data.to_vec())
    }
}
