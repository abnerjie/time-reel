//! 人脸聚类（纯函数，无 IO，便于单测）
//!
//! 参考 immich `PersonService.handleRecognizeFaces` 的「核心点 + 近邻归属」思路，并改成可在内存里一次完成的批处理：
//!
//! 1. 对每张**尚未归属**的人脸，统计它与库内所有人脸（含已归属）的近邻数（余弦距离 ≤ `max_distance`，含自身）
//! 2. 近邻数 ≥ `min_faces` 的是**核心点**；核心点之间互为近邻则并入同一连通分量（DBSCAN 的簇扩展）
//! 3. 每个分量：若其成员的近邻里已有归属某个人物的脸，则归入票数最多的那个已有人物（不会改动已有人物的现有成员，
//!    也不会自动合并两个已有人物）；否则新建一个人物
//! 4. 非核心的未归属脸（边缘点）：归入其最近的、已有归属的近邻所在人物；没有就保持「未归属」
//!
//! 已有人物（含用户命名过的）永远不会被拆散或改名，所以重复运行幂等、增量导入也安全。

use std::collections::HashMap;

use crate::face::dot;

/// 聚类超参
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClusterParams {
    /// 余弦距离（1 - 余弦相似度）上限，≤ 该值视为同一人
    pub max_distance: f32,
    /// 形成一个人物所需的最少相似人脸数（含自身）
    pub min_faces: usize,
}

impl Default for ClusterParams {
    fn default() -> Self {
        // immich 默认 maxDistance=0.5 / minFaces=3；个人相册里一个人出现 2 张就值得成组，所以 min_faces 取 2。
        Self {
            max_distance: 0.5,
            min_faces: 2,
        }
    }
}

/// 聚类输入：一张人脸
#[derive(Debug, Clone)]
pub struct FaceVec {
    pub id: i64,
    /// 已归属的人物 ID，`None` 表示待分配
    pub person_id: Option<i64>,
    /// L2 归一化的特征向量
    pub embedding: Vec<f32>,
}

/// 新分配的目标
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Target {
    /// 归入已有人物
    Existing(i64),
    /// 归入本次新建的第 n 个人物（n 从 0 开始，由调用方负责落库并换成真实 ID）
    New(usize),
}

/// 聚类结果
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ClusterPlan {
    /// 本次需要新建的人物数量
    pub new_people: usize,
    /// `(face_id, target)`：只包含本次**新分配**的人脸
    pub assignments: Vec<(i64, Target)>,
}

struct Dsu(Vec<usize>);
impl Dsu {
    fn new(n: usize) -> Self {
        Self((0..n).collect())
    }
    fn find(&mut self, mut x: usize) -> usize {
        while self.0[x] != x {
            self.0[x] = self.0[self.0[x]];
            x = self.0[x];
        }
        x
    }
    fn union(&mut self, a: usize, b: usize) {
        let (ra, rb) = (self.find(a), self.find(b));
        if ra != rb {
            self.0[rb] = ra;
        }
    }
}

/// 为所有未归属的人脸制定分配方案
pub fn plan_clustering(faces: &[FaceVec], params: ClusterParams) -> ClusterPlan {
    let n = faces.len();
    let unassigned: Vec<usize> = (0..n).filter(|&i| faces[i].person_id.is_none()).collect();
    if unassigned.is_empty() {
        return ClusterPlan::default();
    }
    let min_sim = 1.0 - params.max_distance;

    // 1. 邻接表（仅为未归属脸计算；并行按块切分）
    let neighbors: Vec<Vec<(u32, f32)>> = compute_neighbors(faces, &unassigned, min_sim);

    // 2. 核心点 + 并查集（只在未归属的核心点之间连边）
    let is_core: Vec<bool> = neighbors
        .iter()
        .map(|nb| nb.len() + 1 >= params.min_faces)
        .collect();
    // 未归属脸在 unassigned 中的下标
    let mut slot_of: HashMap<usize, usize> = HashMap::with_capacity(unassigned.len());
    for (slot, &i) in unassigned.iter().enumerate() {
        slot_of.insert(i, slot);
    }
    let mut dsu = Dsu::new(unassigned.len());
    for (slot, nb) in neighbors.iter().enumerate() {
        if !is_core[slot] {
            continue;
        }
        for &(j, _) in nb {
            if let Some(&other) = slot_of.get(&(j as usize)) {
                if is_core[other] {
                    dsu.union(slot, other);
                }
            }
        }
    }

    // 3. 每个核心分量决定目标
    let mut comp_members: HashMap<usize, Vec<usize>> = HashMap::new();
    for slot in 0..unassigned.len() {
        if is_core[slot] {
            comp_members.entry(dsu.find(slot)).or_default().push(slot);
        }
    }
    // 保证输出顺序稳定：按分量内最小人脸 ID 排序
    let mut comps: Vec<(usize, Vec<usize>)> = comp_members.into_iter().collect();
    comps.sort_by_key(|(_, m)| m.iter().map(|&s| faces[unassigned[s]].id).min().unwrap_or(i64::MAX));

    let mut plan = ClusterPlan::default();
    let mut target_of_slot: Vec<Option<Target>> = vec![None; unassigned.len()];
    for (_, members) in &comps {
        // 票：已有人物 → 累计相似度
        let mut votes: HashMap<i64, (usize, f32)> = HashMap::new();
        for &slot in members {
            for &(j, sim) in &neighbors[slot] {
                if let Some(pid) = faces[j as usize].person_id {
                    let e = votes.entry(pid).or_insert((0, 0.0));
                    e.0 += 1;
                    e.1 += sim;
                }
            }
        }
        let target = match votes
            .into_iter()
            .max_by(|a, b| {
                a.1 .0
                    .cmp(&b.1 .0)
                    .then(a.1 .1.partial_cmp(&b.1 .1).unwrap_or(std::cmp::Ordering::Equal))
                    .then(b.0.cmp(&a.0)) // 平票时偏向 ID 小的人物，结果确定
            })
            .map(|(pid, _)| pid)
        {
            Some(pid) => Target::Existing(pid),
            None => {
                let t = Target::New(plan.new_people);
                plan.new_people += 1;
                t
            }
        };
        for &slot in members {
            target_of_slot[slot] = Some(target);
        }
    }

    // 4. 边缘点：最近的「已有归属」邻居（含本轮刚分配的核心点）
    for slot in 0..unassigned.len() {
        if target_of_slot[slot].is_some() {
            continue;
        }
        let mut best: Option<(f32, Target)> = None;
        for &(j, sim) in &neighbors[slot] {
            let t = if let Some(pid) = faces[j as usize].person_id {
                Some(Target::Existing(pid))
            } else {
                slot_of.get(&(j as usize)).and_then(|&s| target_of_slot[s])
            };
            if let Some(t) = t {
                if best.map_or(true, |(bs, _)| sim > bs) {
                    best = Some((sim, t));
                }
            }
        }
        if let Some((_, t)) = best {
            // 注意：这里不写回 target_of_slot，边缘点不作为其他边缘点的跳板，避免链式漂移
            plan.assignments.push((faces[unassigned[slot]].id, t));
        }
    }
    for (slot, t) in target_of_slot.iter().enumerate() {
        if let Some(t) = t {
            plan.assignments.push((faces[unassigned[slot]].id, *t));
        }
    }
    plan.assignments.sort_by_key(|(id, _)| *id);
    plan
}

/// 计算每张未归属脸的近邻 `(下标, 相似度)`，不含自身
fn compute_neighbors(faces: &[FaceVec], unassigned: &[usize], min_sim: f32) -> Vec<Vec<(u32, f32)>> {
    let work = |chunk: &[usize]| -> Vec<Vec<(u32, f32)>> {
        chunk
            .iter()
            .map(|&i| {
                let mut nb = Vec::new();
                for (j, other) in faces.iter().enumerate() {
                    if j == i {
                        continue;
                    }
                    let sim = dot(&faces[i].embedding, &other.embedding);
                    if sim >= min_sim {
                        nb.push((j as u32, sim));
                    }
                }
                nb
            })
            .collect()
    };
    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .min(8);
    // 小规模不值得起线程
    if threads <= 1 || unassigned.len() * faces.len() < 200_000 {
        return work(unassigned);
    }
    let chunk_size = unassigned.len().div_ceil(threads);
    std::thread::scope(|s| {
        let handles: Vec<_> = unassigned
            .chunks(chunk_size)
            .map(|chunk| s.spawn(move || work(chunk)))
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().expect("聚类线程不应 panic"))
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 在 8 维空间里造「以某个轴为中心 + 小扰动」的单位向量
    fn vec_near(axis: usize, jitter: f32, k: usize) -> Vec<f32> {
        let mut v = vec![0.0f32; 8];
        v[axis] = 1.0;
        v[(axis + 1 + k) % 8] += jitter;
        crate::face::l2_normalize(&v)
    }

    fn face(id: i64, person: Option<i64>, axis: usize, k: usize) -> FaceVec {
        FaceVec {
            id,
            person_id: person,
            embedding: vec_near(axis, 0.1 * (k as f32 + 1.0), k),
        }
    }

    #[test]
    fn groups_similar_faces_into_new_people() {
        let params = ClusterParams {
            max_distance: 0.3,
            min_faces: 2,
        };
        let faces = vec![
            face(1, None, 0, 0),
            face(2, None, 0, 1),
            face(3, None, 0, 2),
            face(4, None, 3, 0),
            face(5, None, 3, 1),
            face(6, None, 6, 0), // 孤立：不应成人物
        ];
        let plan = plan_clustering(&faces, params);
        assert_eq!(plan.new_people, 2);
        let t = |id: i64| plan.assignments.iter().find(|(i, _)| *i == id).map(|(_, t)| *t);
        assert_eq!(t(1), t(2));
        assert_eq!(t(2), t(3));
        assert_eq!(t(4), t(5));
        assert_ne!(t(1), t(4));
        assert_eq!(t(6), None);
    }

    #[test]
    fn new_faces_join_existing_person_and_do_not_touch_assigned() {
        let params = ClusterParams {
            max_distance: 0.3,
            min_faces: 2,
        };
        let faces = vec![
            face(1, Some(42), 0, 0),
            face(2, Some(42), 0, 1),
            face(3, None, 0, 2), // 新脸，应并入 42
            face(4, Some(7), 5, 0),
        ];
        let plan = plan_clustering(&faces, params);
        assert_eq!(plan.new_people, 0);
        assert_eq!(plan.assignments, vec![(3, Target::Existing(42))]);
    }

    #[test]
    fn border_face_attaches_to_nearest_person_but_lonely_stays_unassigned() {
        let params = ClusterParams {
            max_distance: 0.3,
            min_faces: 3,
        };
        // 两张已归属 + 一张新脸：新脸近邻数=2(+自身=3)，是核心点 → 并入已有人物
        let faces = vec![
            face(1, Some(1), 0, 0),
            face(2, Some(1), 0, 1),
            face(3, None, 0, 2),
            face(4, None, 4, 0),
        ];
        let plan = plan_clustering(&faces, params);
        assert_eq!(plan.assignments, vec![(3, Target::Existing(1))]);
    }

    #[test]
    fn rerun_is_idempotent_when_everything_assigned() {
        let faces = vec![face(1, Some(1), 0, 0), face(2, Some(1), 0, 1)];
        assert_eq!(plan_clustering(&faces, ClusterParams::default()), ClusterPlan::default());
    }
}
