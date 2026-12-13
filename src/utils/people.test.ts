import { describe, expect, it } from "vitest";
import type { FaceScanStatus, PersonSummary } from "@/types";
import {
  buildPeopleExportSelection,
  buildPersonMergePreview,
  canSubmitMerge,
  detectRenameDuplicateConflict,
  findSelectedPerson,
  formatFaceScanProgress,
  formatMergeSuccessToast,
  formatPersonBadgeLabel,
  getFaceScanError,
  getMergeTargetCandidates,
  getPersonAvatarFallback,
  isFaceScanRunning,
  resolveMultiMergePlan,
  resolvePeopleEmptyState,
  selectExportablePersonIds,
  shouldShowRenameMergeAction,
  sortPeople,
  summarizePeopleHeader,
  togglePersonSelection,
} from "./people";

function makeStatus(overrides: {
  running?: boolean;
  progress?: Partial<FaceScanStatus["progress"]>;
  stats?: Partial<FaceScanStatus["stats"]>;
  models_ready?: boolean;
  model_dir?: string;
  model_help?: string;
} = {}): FaceScanStatus {
  return {
    running: overrides.running ?? false,
    progress: {
      phase: "idle",
      total: 0,
      done: 0,
      faces_found: 0,
      failed: 0,
      current: "",
      download_file: null,
      download_received: 0,
      download_total: 0,
      message: null,
      ...overrides.progress,
    },
    stats: {
      photo_total: 10,
      photo_scanned: 0,
      photo_pending: 10,
      face_total: 0,
      person_total: 0,
      unassigned_faces: 0,
      ...overrides.stats,
    },
    models_ready: overrides.models_ready ?? false,
    model_dir: overrides.model_dir ?? "/models",
    model_help: overrides.model_help ?? "手动安装指引",
  };
}

function makePerson(overrides: Partial<PersonSummary> = {}): PersonSummary {
  return {
    id: 1,
    name: null,
    display_name: "未命名 1",
    is_named: false,
    photo_count: 5,
    face_count: 5,
    cover_path: null,
    tag_id: null,
    tag_name: null,
    earliest_taken_at: null,
    latest_taken_at: null,
    ...overrides,
  };
}

describe("formatFaceScanProgress", () => {
  it("非运行状态返回 null", () => {
    expect(formatFaceScanProgress(null)).toBeNull();
    expect(formatFaceScanProgress(makeStatus({ running: false }))).toBeNull();
    expect(
      formatFaceScanProgress(makeStatus({ running: false, progress: { phase: "done" } })),
    ).toBeNull();
  });

  it("downloading 阶段展示百分比与文件名", () => {
    const status = makeStatus({
      running: true,
      progress: {
        phase: "downloading",
        download_file: "det_10g.onnx",
        download_received: 4_500_000,
        download_total: 10_000_000,
      },
    });
    expect(formatFaceScanProgress(status)).toEqual({
      label: "下载模型 45% (det_10g.onnx)",
      percent: 45,
      indeterminate: false,
    });
  });

  it("downloading 阶段未知总大小时走不确定进度", () => {
    const status = makeStatus({
      running: true,
      progress: {
        phase: "downloading",
        download_file: "w600k_r50.onnx",
        download_received: 0,
        download_total: 0,
      },
    });
    expect(formatFaceScanProgress(status)).toEqual({
      label: "下载模型 (w600k_r50.onnx)",
      percent: null,
      indeterminate: true,
    });
  });

  it("scanning 阶段展示已处理 done/total 与进度百分比", () => {
    const status = makeStatus({
      running: true,
      progress: {
        phase: "scanning",
        done: 30,
        total: 120,
      },
    });
    expect(formatFaceScanProgress(status)).toEqual({
      label: "已处理 30/120",
      percent: 25,
      indeterminate: false,
    });
  });

  it("clustering 与 loading 阶段展示对应文案", () => {
    expect(
      formatFaceScanProgress(
        makeStatus({ running: true, progress: { phase: "clustering" } }),
      ),
    ).toEqual({
      label: "聚类中",
      percent: null,
      indeterminate: true,
    });
    expect(
      formatFaceScanProgress(
        makeStatus({ running: true, progress: { phase: "loading" } }),
      ),
    ).toEqual({
      label: "加载模型中…",
      percent: null,
      indeterminate: true,
    });
  });

  it("start_face_scan 刚启动 running=true 但 phase 仍为 idle 时识别为运行中", () => {
    const status = makeStatus({ running: true, progress: { phase: "idle" } });
    expect(isFaceScanRunning(status)).toBe(true);
    expect(formatFaceScanProgress(status)).toEqual({
      label: "准备扫描…",
      percent: null,
      indeterminate: true,
    });
  });
});

describe("getFaceScanError & resolvePeopleEmptyState", () => {
  it("error 阶段原样保留后端 message", () => {
    const raw = "下载人脸识别模型失败：连接超时\n\n手动安装说明：\nhttps://example.com/det_10g.onnx";
    const status = makeStatus({
      running: false,
      progress: { phase: "error", message: raw },
    });
    expect(getFaceScanError(status)).toBe(raw);
    expect(resolvePeopleEmptyState(status, 0)).toBe("error");
  });

  it("从未扫描返回 never-scanned", () => {
    const status = makeStatus({
      running: false,
      progress: { phase: "idle" },
      stats: { photo_total: 20, photo_scanned: 0, photo_pending: 20 },
    });
    expect(resolvePeopleEmptyState(status, 0)).toBe("never-scanned");
  });

  it("扫描中无人物返回 scanning", () => {
    const status = makeStatus({
      running: true,
      progress: { phase: "scanning", done: 1, total: 10 },
    });
    expect(resolvePeopleEmptyState(status, 0)).toBe("scanning");
  });

  it("扫描完成但 0 人返回 empty-after-scan", () => {
    expect(
      resolvePeopleEmptyState(
        makeStatus({ running: false, progress: { phase: "done" } }),
        0,
      ),
    ).toBe("empty-after-scan");

    // 重启后 phase 回到 idle，但库里所有照片都已扫描过且无人物
    expect(
      resolvePeopleEmptyState(
        makeStatus({
          running: false,
          progress: { phase: "idle" },
          stats: { photo_total: 10, photo_scanned: 10, photo_pending: 0 },
        }),
        0,
      ),
    ).toBe("empty-after-scan");
  });

  it("有人物时返回 none", () => {
    expect(
      resolvePeopleEmptyState(
        makeStatus({ running: true, progress: { phase: "scanning" } }),
        3,
      ),
    ).toBe("none");
  });
});

describe("sortPeople / getPersonAvatarFallback / summarizePeopleHeader / findSelectedPerson", () => {
  it("已命名人物排在前面，组内按照片数倒序、ID 升序", () => {
    const list: PersonSummary[] = [
      makePerson({ id: 3, is_named: false, photo_count: 50, display_name: "未命名 1" }),
      makePerson({ id: 2, is_named: true, name: "爸爸", display_name: "爸爸", photo_count: 10 }),
      makePerson({ id: 1, is_named: true, name: "妈妈", display_name: "妈妈", photo_count: 25 }),
      makePerson({ id: 4, is_named: false, photo_count: 50, display_name: "未命名 2" }),
    ];
    expect(sortPeople(list).map((p) => p.id)).toEqual([1, 2, 3, 4]);
  });

  it("头像缺失时：已命名取首字符大写，未命名返回 ◌", () => {
    expect(
      getPersonAvatarFallback(
        makePerson({ is_named: true, name: "alice", display_name: "alice" }),
      ),
    ).toEqual({ text: "A", isInitial: true });

    expect(
      getPersonAvatarFallback(
        makePerson({ is_named: true, name: "妈妈", display_name: "妈妈" }),
      ),
    ).toEqual({ text: "妈", isInitial: true });

    expect(getPersonAvatarFallback(makePerson({ is_named: false }))).toEqual({
      text: "◌",
      isInitial: false,
    });
  });

  it("统计人数与含人脸照片数", () => {
    const list = [
      makePerson({ id: 1, photo_count: 12 }),
      makePerson({ id: 2, photo_count: 8 }),
    ];
    expect(summarizePeopleHeader(list)).toEqual({
      personCount: 2,
      facePhotoCount: 20,
    });
  });

  it("能从 URL 参数定位人物", () => {
    const list = [makePerson({ id: 7, display_name: "小明" })];
    expect(findSelectedPerson(list, "7")?.display_name).toBe("小明");
    expect(findSelectedPerson(list, "99")).toBeNull();
    expect(findSelectedPerson(list, "abc")).toBeNull();
    expect(findSelectedPerson(list, null)).toBeNull();
  });
});

describe("people multi-select export helpers", () => {
  const peopleList: PersonSummary[] = [
    makePerson({ id: 1, name: "小明", display_name: "小明", is_named: true, photo_count: 15 }),
    makePerson({ id: 2, name: "小红", display_name: "小红", is_named: true, photo_count: 8 }),
    makePerson({ id: 3, name: null, display_name: "未命名 1", is_named: false, photo_count: 20 }),
    makePerson({ id: 4, name: "空人物", display_name: "空人物", is_named: true, photo_count: 0 }),
  ];

  it("支持多选切换与区分已命名/全部可导出人物", () => {
    let selected = togglePersonSelection([], 1);
    selected = togglePersonSelection(selected, 3);
    expect(selected).toEqual([1, 3]);
    selected = togglePersonSelection(selected, 1);
    expect(selected).toEqual([3]);

    expect(selectExportablePersonIds(peopleList, false)).toEqual([1, 2, 3]);
    expect(selectExportablePersonIds(peopleList, true)).toEqual([1, 2]);
  });

  it("构造 PersonIds 导出来源、未命名标记与动态模板样例，并屏蔽空导出", () => {
    const sel = buildPeopleExportSelection(peopleList, [1, 3, 4]);
    expect(sel).not.toBeNull();
    expect(sel?.personIds).toEqual([1, 3]);
    expect(sel?.hasUnnamed).toBe(true);
    expect(sel?.source).toEqual({ kind: "person_ids", person_ids: [1, 3] });
    expect(sel?.templateSample).toEqual({
      category: "人物",
      tag: "小明",
      person: "小明",
    });

    const singleUnnamed = buildPeopleExportSelection(peopleList, [3]);
    expect(singleUnnamed?.templateSample).toEqual({
      category: "人物",
      tag: "未命名 1",
      person: "未命名 1",
    });

    expect(buildPeopleExportSelection(peopleList, [])).toBeNull();
    expect(buildPeopleExportSelection(peopleList, [4])).toBeNull();
    expect(buildPeopleExportSelection([], [1])).toBeNull();
  });
});

describe("people merge helpers", () => {
  const personA = makePerson({
    id: 1,
    name: "A",
    display_name: "A",
    is_named: true,
    photo_count: 3,
    face_count: 4,
  });
  const personB = makePerson({
    id: 2,
    name: "B",
    display_name: "B",
    is_named: true,
    photo_count: 12,
    face_count: 15,
  });
  const unnamed1 = makePerson({
    id: 3,
    name: null,
    display_name: "未命名 1",
    is_named: false,
    photo_count: 5,
    face_count: 6,
  });
  const unnamed2 = makePerson({
    id: 4,
    name: null,
    display_name: "未命名 2",
    is_named: false,
    photo_count: 7,
    face_count: 9,
  });
  const allPeople = [personA, personB, unnamed1, unnamed2];

  it("目标列表严格排除源人物，且不允许把人物合并到自己", () => {
    expect(getMergeTargetCandidates(allPeople, [personA.id]).map((p) => p.id)).toEqual([2, 3, 4]);
    expect(getMergeTargetCandidates(allPeople, [1, 3]).map((p) => p.id)).toEqual([2, 4]);
    expect(buildPersonMergePreview([personA], personA)).toBeNull();
    expect(buildPersonMergePreview([personA], null)).toBeNull();
    expect(buildPersonMergePreview([], personB)).toBeNull();
  });

  it("单源合并：生成 N = M + K 计数文案，且清晰区分四种命名/未命名组合", () => {
    // 1. 两边都有名字且不同：保留目标名字，提示可合并后重命名
    const bothNamed = buildPersonMergePreview([personA], personB);
    expect(bothNamed).not.toBeNull();
    expect(bothNamed?.estimatedTotalPhotos).toBe(15);
    expect(bothNamed?.estimatedTotalFaces).toBe(19);
    expect(bothNamed?.nameRule).toBe("both-named-keep-target");
    expect(bothNamed?.resultingName).toBe("B");
    expect(bothNamed?.summaryText).toBe(
      "把 A（3 张 / 4 张脸） 并入 B（12 张 / 15 张脸）；合并后 A 组消失，A 的照片和脸会归到 B，共 15 张",
    );
    expect(bothNamed?.nameNoticeText).toBe("合并后保留目标名字「B」，可在合并后重命名");

    // 2. 目标未命名而源已命名：继承源名字
    const inheritSource = buildPersonMergePreview([personA], unnamed1);
    expect(inheritSource?.estimatedTotalPhotos).toBe(8); // 3 + 5
    expect(inheritSource?.nameRule).toBe("inherit-source");
    expect(inheritSource?.resultingName).toBe("A");
    expect(inheritSource?.nameNoticeText).toBe("合并后保留源名字「A」");
    expect(inheritSource?.summaryText).toContain("共 8 张");

    // 3. 目标已命名而源未命名：保留目标名字
    const keepTarget = buildPersonMergePreview([unnamed1], personB);
    expect(keepTarget?.estimatedTotalPhotos).toBe(17); // 5 + 12
    expect(keepTarget?.nameRule).toBe("keep-target");
    expect(keepTarget?.resultingName).toBe("B");
    expect(keepTarget?.nameNoticeText).toBe("合并后保留目标名字「B」");

    // 4. 两边都未命名：沿用目标「未命名 N」并提示可合并后重命名
    const bothUnnamed = buildPersonMergePreview([unnamed1], unnamed2);
    expect(bothUnnamed?.estimatedTotalPhotos).toBe(12); // 5 + 7
    expect(bothUnnamed?.nameRule).toBe("both-unnamed");
    expect(bothUnnamed?.resultingName).toBe("未命名 2");
    expect(bothUnnamed?.nameNoticeText).toBe("合并后仍为「未命名 2」，可在合并后重命名");

    expect(formatPersonBadgeLabel(unnamed1)).toBe("未命名 1（5 张 / 6 张脸）");
  });

  it("多选合并：未选目标或不足 2 人返回 null，选定目标后其余全部作为源并汇总计数", () => {
    expect(resolveMultiMergePlan([personA], personA.id)).toBeNull();
    expect(resolveMultiMergePlan([personA, personB], null)).toBeNull();
    expect(resolveMultiMergePlan([personA, personB], 999)).toBeNull();

    const plan = resolveMultiMergePlan([personA, unnamed1, personB], personB.id);
    expect(plan).not.toBeNull();
    expect(plan?.target.id).toBe(personB.id);
    expect(plan?.sources.map((s) => s.id)).toEqual([personA.id, unnamed1.id]);

    const preview = buildPersonMergePreview(plan!.sources, plan!.target);
    expect(preview?.estimatedTotalPhotos).toBe(20); // 12 + 3 + 5
    expect(preview?.estimatedTotalFaces).toBe(25); // 15 + 4 + 6
    expect(preview?.summaryText).toContain("合并后这 2 组消失");
    expect(preview?.summaryText).toContain("共 20 张");
    expect(preview?.nameNoticeText).toBe("合并后保留目标名字「B」，可在合并后重命名");
  });

  it("提交校验要求有效预览 + 不可撤销确认勾选 + 非执行中，并生成完成提示文案", () => {
    const preview = buildPersonMergePreview([personA], personB);
    expect(canSubmitMerge(null, true, false)).toBe(false);
    expect(canSubmitMerge(preview, false, false)).toBe(false);
    expect(canSubmitMerge(preview, true, true)).toBe(false);
    expect(canSubmitMerge(preview, true, false)).toBe(true);

    expect(formatMergeSuccessToast([personA], "B", 15)).toBe("已把 A 并入 B，现在共 15 张");
    expect(formatMergeSuccessToast([personA, unnamed1], "B", 19)).toBe(
      "已把 A、未命名 1 并入 B，现在共 19 张",
    );
  });

  it("识别 rename_person 撞名错误并判断是否给出「合并到「X」」按钮", () => {
    const backendErr =
      "已有人物叫「B」。如果是同一个人，请使用「合并」把两组照片归到一起";
    const match = detectRenameDuplicateConflict(backendErr, allPeople, personA.id);
    expect(match).not.toBeNull();
    expect(match?.conflictName).toBe("B");
    expect(match?.targetPerson?.id).toBe(personB.id);
    expect(shouldShowRenameMergeAction(match)).toBe(true);

    // 匹配不到对应目标（或恰好等于当前人物自己）时不显示直接合并按钮
    const selfMatch = detectRenameDuplicateConflict(backendErr, allPeople, personB.id);
    expect(selfMatch?.conflictName).toBe("B");
    expect(selfMatch?.targetPerson).toBeNull();
    expect(shouldShowRenameMergeAction(selfMatch)).toBe(false);

    // 非撞名错误返回 null
    expect(
      detectRenameDuplicateConflict("名字太长（最多 40 个字符）", allPeople, personA.id),
    ).toBeNull();
    expect(detectRenameDuplicateConflict(null, allPeople, personA.id)).toBeNull();
  });
});
