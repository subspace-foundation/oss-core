//! The vendored npc vectors are byte-identical to subspace-extensions at
//! `NPC_VECTORS_COMMIT`, and the quest vectors at `QUEST_VECTORS_COMMIT`:
//! each file's git blob id is the one recorded in `vectors/npc-blobs.txt` or
//! `vectors/quest-blobs.txt`, which are `git ls-tree` of that commit's
//! `conformance/vectors/npc/`.
use sha1::{Digest, Sha1};
use std::collections::BTreeMap;
use std::path::Path;

fn blob_id(bytes: &[u8]) -> String {
    let mut h = Sha1::new();
    h.update(format!("blob {}\0", bytes.len()).as_bytes());
    h.update(bytes);
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

#[test]
fn vendored_npc_vectors_match_the_recorded_blob_ids() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("vectors");
    for (dir, list) in [("npc", "npc-blobs.txt"), ("quest", "quest-blobs.txt")] {
        let recorded: BTreeMap<String, String> = std::fs::read_to_string(root.join(list))
            .unwrap()
            .lines()
            .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
            .map(|l| {
                let (id, name) = l.split_once(' ').unwrap();
                (name.to_string(), id.to_string())
            })
            .collect();
        let mut vendored = BTreeMap::new();
        for e in std::fs::read_dir(root.join(dir)).unwrap() {
            let p = e.unwrap().path();
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            vendored.insert(name, blob_id(&std::fs::read(&p).unwrap()));
        }
        assert_eq!(vendored, recorded, "{dir}/ against {list}");
    }
}
