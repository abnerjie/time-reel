import { describe, expect, it } from "vitest";
import type { FaceScanStatus, PersonSummary } from "@/types";
import {
  findSelectedPerson,
  formatFaceScanProgress,
  getFaceScanError,
  getPersonAvatarFallback,
  isFaceScanRunning,
  resolvePeopleEmptyState,
  sortPeople,
  summarizePeopleHeader,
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
