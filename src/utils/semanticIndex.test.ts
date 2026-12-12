import { describe, expect, it } from "vitest";
import {
  classifySemanticConfidence,
  deriveSemanticCardViewModel,
  describeSemanticQueryStatus,
  extractSemanticMatch,
  formatSemanticBadge,
  formatSemanticDownloadProgress,
  formatSemanticIndexingProgress,
} from "@/utils/semanticIndex";
import type { MatchReason, SemanticIndexStatus } from "@/types";

function makeStatus(overrides: Partial<SemanticIndexStatus> = {}): SemanticIndexStatus {
  return {
    running: false,
    paused: false,
    enabled: true,
    auto_index_on_import: false,
    min_similarity: 0.25,
    relative_margin: 0.035,
    top_k: 150,
    model_id: "cn-clip-rn50",
    model_version: 1,
    models_state: "ready",
    models_ready: true,
    model_source: "exe_models",
    model_dir: "D:/TimeReel/models",
    model_error: null,
    model_help: "请将模型放入 models 目录",
    download_url_configured: false,
    download_base_url: null,
    progress: {
      phase: "idle",
      total: 0,
      done: 0,
      indexed: 0,
      failed: 0,
      skipped: 0,
      current: "",
      download_file: null,
      download_received: 0,
      download_total: 0,
      message: null,
    },
    stats: {
      photo_total: 919,
      photo_indexed: 0,
      photo_pending: 919,
      photo_failed: 0,
      photo_skipped: 0,
      embedding_count: 0,
    },
    ...overrides,
  };
}

describe("semanticIndex status card view model", () => {
  it("shows model_missing cleanly when offline without throwing", () => {
    const vm = deriveSemanticCardViewModel(null, true);
    expect(vm.kind).toBe("model_missing");
    expect(vm.badgeText).toBe("模型未就绪");
    expect(vm.canStart).toBe(false);
    expect(vm.canPause).toBe(false);
  });

  it("shows model_missing and model_corrupted with download allowed and start blocked", () => {
    const missing = deriveSemanticCardViewModel(
      makeStatus({
        models_state: "missing",
        models_ready: false,
        model_error: "模型文件缺失或损坏：未找到模型",
      }),
    );
    expect(missing.kind).toBe("model_missing");
    expect(missing.badgeText).toBe("模型未就绪");
    expect(missing.canDownload).toBe(true);
    expect(missing.canStart).toBe(false);

    const corrupted = deriveSemanticCardViewModel(
      makeStatus({
        models_state: "corrupted",
        models_ready: false,
        model_error: "模型文件缺失或损坏：BLAKE3 不一致",
      }),
    );
    expect(corrupted.kind).toBe("model_corrupted");
    expect(corrupted.badgeText).toBe("模型已损坏");
    expect(corrupted.tone).toBe("red");
    expect(corrupted.detail).toContain("BLAKE3");
  });

  it("formats downloading X% state and allows cancel", () => {
    const vm = deriveSemanticCardViewModel(
      makeStatus({
        running: true,
        models_ready: false,
        models_state: "missing",
        progress: {
          phase: "downloading",
          total: 0,
          done: 0,
          indexed: 0,
          failed: 0,
          skipped: 0,
          current: "",
          download_file: "rn50_vision_fp16storage_opset14.onnx",
          download_received: 50 * 1024 * 1024,
          download_total: 100 * 1024 * 1024,
          message: "正在下载",
        },
      }),
    );
    expect(vm.kind).toBe("downloading");
    expect(vm.badgeText).toBe("下载中 50%");
    expect(vm.progressPercent).toBe(50);
    expect(vm.canCancel).toBe(true);
    expect(vm.canPause).toBe(false);
    expect(vm.canStart).toBe(false);
  });

  it("formats indexing done/total state and enables pause + cancel", () => {
    const vm = deriveSemanticCardViewModel(
      makeStatus({
        running: true,
        progress: {
          phase: "indexing",
          total: 919,
          done: 460,
          indexed: 458,
          failed: 1,
          skipped: 1,
          current: "IMG_0460.JPG",
          download_file: null,
          download_received: 0,
          download_total: 0,
          message: null,
        },
      }),
    );
    expect(vm.kind).toBe("indexing");
    expect(vm.badgeText).toBe("索引中 460/919");
    expect(vm.progressPercent).toBe(50);
    expect(vm.detail).toContain("IMG_0460.JPG");
    expect(vm.canPause).toBe(true);
    expect(vm.canCancel).toBe(true);
    expect(vm.canRebuild).toBe(false);
  });

  it("handles paused, completed, disabled, and error states", () => {
    const paused = deriveSemanticCardViewModel(
      makeStatus({
        paused: true,
        stats: {
          photo_total: 100,
          photo_indexed: 40,
          photo_pending: 60,
          photo_failed: 0,
          photo_skipped: 0,
          embedding_count: 40,
        },
      }),
    );
    expect(paused.kind).toBe("paused");
    expect(paused.canStart).toBe(true);
    expect(paused.startLabel).toBe("继续索引");
    expect(paused.canRebuild).toBe(true);

    const completed = deriveSemanticCardViewModel(
      makeStatus({
        stats: {
          photo_total: 919,
          photo_indexed: 919,
          photo_pending: 0,
          photo_failed: 0,
          photo_skipped: 0,
          embedding_count: 919,
        },
      }),
    );
    expect(completed.kind).toBe("completed");
    expect(completed.badgeText).toBe("已完成");
    expect(completed.progressPercent).toBe(100);
    expect(completed.canStart).toBe(false);
    expect(completed.canRebuild).toBe(true);

    const disabled = deriveSemanticCardViewModel(
      makeStatus({ enabled: false }),
    );
    expect(disabled.kind).toBe("disabled");
    expect(disabled.badgeText).toBe("未启用");

    const errored = deriveSemanticCardViewModel(
      makeStatus({
        progress: {
          phase: "error",
          total: 10,
          done: 3,
          indexed: 3,
          failed: 1,
          skipped: 0,
          current: "",
          download_file: null,
          download_received: 0,
          download_total: 0,
          message: "磁盘空间不足",
        },
      }),
    );
    expect(errored.kind).toBe("error");
    expect(errored.detail).toBe("磁盘空间不足");
    expect(errored.canStart).toBe(true);
  });

  it("formats download and indexing helper labels safely on zero totals", () => {
    expect(
      formatSemanticDownloadProgress({
        download_received: 0,
        download_total: 0,
        download_file: null,
      }).percent,
    ).toBeNull();
    expect(
      formatSemanticIndexingProgress({ done: 0, total: 0, current: "" }).percent,
    ).toBeNull();
  });
});

describe("semantic similarity badge & query status helpers", () => {
  it("classifies raw cosine similarity into high/medium/low tiers without misleading percentages", () => {
    expect(classifySemanticConfidence(0.525)).toBe("high");
    expect(classifySemanticConfidence(0.5)).toBe("high");
    expect(classifySemanticConfidence(0.487)).toBe("medium");
    expect(classifySemanticConfidence(0.465)).toBe("medium");
    expect(classifySemanticConfidence(0.451)).toBe("low");
    expect(classifySemanticConfidence(0.52, true)).toBe("low");
    expect(classifySemanticConfidence(Number.NaN)).toBe("low");
  });

  it("extracts semantic match reason and formats tiered / relative badges while keeping raw cosine in title", () => {
    const reasons: MatchReason[] = [
      { kind: "place_match", label: "深圳" },
      {
        kind: "semantic",
        score: 0.5127,
        model_id: "cn-clip-rn50",
        model_version: 1,
        confidence: "high",
        low_confidence: false,
        rank: 1,
      },
    ];
    const match = extractSemanticMatch(reasons);
    expect(match).toEqual({
      score: 0.5127,
      model_id: "cn-clip-rn50",
      model_version: 1,
      confidence: "high",
      low_confidence: false,
      rank: 1,
    });
    const highBadge = formatSemanticBadge(match!);
    expect(highBadge.label).toBe("高匹配");
    expect(highBadge.tone).toBe("emerald");
    expect(highBadge.label).not.toContain("%");
    expect(highBadge.title).toContain("0.513");
    expect(highBadge.title).toContain("cn-clip-rn50 v1");

    // 中匹配（未传 confidence 时按分数自动推算，向后兼容）
    const medMatch = extractSemanticMatch([
      { kind: "semantic", score: 0.4731, model_id: "cn-clip-rn50", model_version: 1 },
    ]);
    const medBadge = formatSemanticBadge(medMatch!);
    expect(medBadge.label).toBe("中匹配");
    expect(medBadge.tone).toBe("sky");
    expect(medBadge.title).toContain("0.473");

    // 低置信度降级：前 3 名展示相对名次「最接近 #1」，其余展示「弱相关」，title 仍保留原始余弦
    const lowTop1 = formatSemanticBadge({
      score: 0.4301,
      model_id: "cn-clip-rn50",
      model_version: 1,
      confidence: "low",
      low_confidence: true,
      rank: 1,
    });
    expect(lowTop1.label).toBe("最接近 #1");
    expect(lowTop1.tone).toBe("amber");
    expect(lowTop1.title).toContain("0.430");
    expect(lowTop1.title).toContain("近似候选");

    const lowRank5 = formatSemanticBadge({
      score: 0.415,
      model_id: "cn-clip-rn50",
      model_version: 1,
      confidence: "low",
      low_confidence: true,
      rank: 5,
    });
    expect(lowRank5.label).toBe("弱相关");
    expect(lowRank5.tone).toBe("amber");

    expect(extractSemanticMatch([{ kind: "favorite_match" }])).toBeNull();
  });

  it("describes semantic query status variants cleanly including low-confidence degradation", () => {
    expect(describeSemanticQueryStatus({ status: "not_needed" }).pill).toBeNull();

    const used = describeSemanticQueryStatus(
      { status: "used", model_id: "cn-clip-rn50", indexed: 919, total: 919 },
      "日落",
    );
    expect(used.pill).toContain("919/919");
    expect(used.banner).toBeNull();

    const lowConfUsed = describeSemanticQueryStatus(
      { status: "used", model_id: "cn-clip-rn50", indexed: 300, total: 300 },
      "猫",
      true,
      "库中可能缺少高度匹配的画面（最高余弦 0.451），已按接近度展示最相近的 20 张候选照片",
    );
    expect(lowConfUsed.pillTone).toBe("amber");
    expect(lowConfUsed.pill).toContain("低置信度");
    expect(lowConfUsed.banner).toContain("0.451");

    const lowConfPartial = describeSemanticQueryStatus(
      { status: "partial_indexed", model_id: "cn-clip-rn50", indexed: 100, total: 300 },
      "猫",
      true,
    );
    expect(lowConfPartial.pillTone).toBe("amber");
    expect(lowConfPartial.banner).toContain("100/300");

    const partial = describeSemanticQueryStatus(
      { status: "partial_indexed", model_id: "cn-clip-rn50", indexed: 300, total: 919 },
      "火锅",
    );
    expect(partial.pillTone).toBe("gold");
    expect(partial.banner).toContain("300/919");

    const missing = describeSemanticQueryStatus({ status: "model_missing" }, "猫");
    expect(missing.pill).toBe("模型未就绪");
    expect(missing.banner).toContain("降级");

    const corrupted = describeSemanticQueryStatus(
      { status: "model_corrupted", reason: "BLAKE3 校验不一致" },
      "猫",
    );
    expect(corrupted.pillTone).toBe("red");
    expect(corrupted.banner).toContain("BLAKE3");
  });
});
