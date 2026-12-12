import type {
  MatchReason,
  SemanticConfidence,
  SemanticIndexProgress,
  SemanticIndexStats,
  SemanticIndexStatus,
  SemanticQueryStatus,
} from "@/types";

export type SemanticCardKind =
  | "loading"
  | "model_missing"
  | "model_corrupted"
  | "disabled"
  | "not_indexed"
  | "downloading"
  | "loading_model"
  | "indexing"
  | "paused"
  | "completed"
  | "partial"
  | "error";

export interface SemanticCardViewModel {
  kind: SemanticCardKind;
  badgeText: string;
  tone: "muted" | "gold" | "sky" | "emerald" | "amber" | "red";
  summary: string;
  detail: string | null;
  progressPercent: number | null;
  canDownload: boolean;
  canStart: boolean;
  startLabel: string;
  canPause: boolean;
  canCancel: boolean;
  canRebuild: boolean;
}

export function formatBytesMiB(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0.0 MB";
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

export function calcPercent(done: number, total: number): number | null {
  if (!Number.isFinite(done) || !Number.isFinite(total) || total <= 0) return null;
  return Math.max(0, Math.min(100, Math.round((done / total) * 100)));
}

export function formatSemanticDownloadProgress(
  progress: Pick<SemanticIndexProgress, "download_received" | "download_total" | "download_file">,
): { percent: number | null; label: string } {
  const pct = calcPercent(progress.download_received, progress.download_total);
  const filePart = progress.download_file ? ` ${progress.download_file}` : "";
  if (pct !== null && progress.download_total > 0) {
    return {
      percent: pct,
      label: `下载中 ${pct}%（${formatBytesMiB(progress.download_received)} / ${formatBytesMiB(progress.download_total)}）${filePart}`,
    };
  }
  return {
    percent: null,
    label: `正在下载模型…${filePart}`,
  };
}

export function formatSemanticIndexingProgress(
  progress: Pick<SemanticIndexProgress, "done" | "total" | "current">,
  stats?: Pick<SemanticIndexStats, "photo_indexed" | "photo_total">,
): { percent: number | null; label: string } {
  const total = progress.total > 0 ? progress.total : (stats?.photo_total ?? 0);
  const done = progress.total > 0 ? progress.done : (stats?.photo_indexed ?? 0);
  const pct = calcPercent(done, total);
  if (total > 0) {
    return {
      percent: pct,
      label: `索引中 ${done}/${total}（${pct ?? 0}%）`,
    };
  }
  return {
    percent: null,
    label: "正在准备索引任务…",
  };
}

/**
 * 将后端返回的 `SemanticIndexStatus` 规整为前端状态卡的确定性展示模型。
 * 纯函数，确保离线 / 模型缺失 / 模型损坏时永远返回清晰引导而不是抛错。
 */
export function deriveSemanticCardViewModel(
  status: SemanticIndexStatus | null,
  offlineFallback = false,
): SemanticCardViewModel {
  if (!status) {
    if (offlineFallback) {
      return {
        kind: "model_missing",
        badgeText: "模型未就绪",
        tone: "amber",
        summary: "离线语义索引模型未就绪，结构化与关键词搜索仍正常可用。",
        detail: null,
        progressPercent: null,
        canDownload: false,
        canStart: false,
        startLabel: "开始索引",
        canPause: false,
        canCancel: false,
        canRebuild: false,
      };
    }
    return {
      kind: "loading",
      badgeText: "检查中",
      tone: "muted",
      summary: "正在检查离线语义模型与索引状态…",
      detail: null,
      progressPercent: null,
      canDownload: false,
      canStart: false,
      startLabel: "开始索引",
      canPause: false,
      canCancel: false,
      canRebuild: false,
    };
  }

  const { running, paused, enabled, models_ready, models_state, progress, stats } = status;

  // 1. 正在运行：下载 / 加载 / 索引
  if (running) {
    if (progress.phase === "downloading") {
      const dl = formatSemanticDownloadProgress(progress);
      return {
        kind: "downloading",
        badgeText: dl.percent !== null ? `下载中 ${dl.percent}%` : "下载中",
        tone: "sky",
        summary: dl.label,
        detail: progress.message,
        progressPercent: dl.percent,
        canDownload: false,
        canStart: false,
        startLabel: "开始索引",
        canPause: false,
        canCancel: true,
        canRebuild: false,
      };
    }
    if (progress.phase === "loading") {
      return {
        kind: "loading_model",
        badgeText: "加载模型",
        tone: "gold",
        summary: progress.message || "正在校验并加载 Chinese-CLIP RN50 模型…",
        detail: null,
        progressPercent: null,
        canDownload: false,
        canStart: false,
        startLabel: "开始索引",
        canPause: false,
        canCancel: true,
        canRebuild: false,
      };
    }
    const idx = formatSemanticIndexingProgress(progress, stats);
    return {
      kind: "indexing",
      badgeText: progress.total > 0 ? `索引中 ${progress.done}/${progress.total}` : "索引中",
      tone: "gold",
      summary: idx.label,
      detail: progress.current ? `当前处理：${progress.current}` : progress.message,
      progressPercent: idx.percent,
      canDownload: false,
      canStart: false,
      startLabel: "开始索引",
      canPause: true,
      canCancel: true,
      canRebuild: false,
    };
  }

  // 2. 模型损坏或缺失（离线场景不报错，温和引导并保证结构化搜索可用）
  if (!models_ready) {
    const corrupted = models_state === "corrupted";
    return {
      kind: corrupted ? "model_corrupted" : "model_missing",
      badgeText: corrupted ? "模型已损坏" : "模型未就绪",
      tone: corrupted ? "red" : "amber",
      summary: corrupted
        ? "模型文件校验未通过，语义通道已自动关闭（结构化与关键词搜索不受影响）"
        : "模型未就绪，语义通道已自动关闭（结构化与关键词搜索不受影响）",
      detail: status.model_error || progress.message,
      progressPercent: null,
      canDownload: true,
      canStart: false,
      startLabel: "开始索引",
      canPause: false,
      canCancel: false,
      canRebuild: false,
    };
  }

  // 3. 上次任务出错
  if (progress.phase === "error" && progress.message) {
    return {
      kind: "error",
      badgeText: "索引异常",
      tone: "red",
      summary: "上次语义索引任务未完成，可重试继续索引",
      detail: progress.message,
      progressPercent: calcPercent(stats.photo_indexed, stats.photo_total),
      canDownload: true,
      canStart: stats.photo_total > 0,
      startLabel: stats.photo_indexed > 0 ? "继续索引" : "开始索引",
      canPause: false,
      canCancel: false,
      canRebuild: stats.photo_total > 0,
    };
  }

  // 4. 用户显式关闭了语义通道
  if (!enabled) {
    return {
      kind: "disabled",
      badgeText: "未启用",
      tone: "muted",
      summary: `语义搜图已关闭（库内已索引 ${stats.photo_indexed}/${stats.photo_total} 张）`,
      detail: "开启后支持用中文直接搜索画面内容（如「猫」「火锅」「海边日落」）。",
      progressPercent: calcPercent(stats.photo_indexed, stats.photo_total),
      canDownload: false,
      canStart: stats.photo_total > 0,
      startLabel: stats.photo_indexed > 0 ? "启用并继续" : "开始索引",
      canPause: false,
      canCancel: false,
      canRebuild: stats.photo_indexed > 0,
    };
  }

  // 5. 暂停态
  if (paused || progress.phase === "paused") {
    const pct = calcPercent(stats.photo_indexed, stats.photo_total);
    return {
      kind: "paused",
      badgeText: "已暂停",
      tone: "amber",
      summary: `已暂停：已索引 ${stats.photo_indexed}/${stats.photo_total} 张，剩余 ${stats.photo_pending} 张`,
      detail: progress.message || "已处理向量均已保存，点击「继续索引」可无缝续跑。",
      progressPercent: pct,
      canDownload: false,
      canStart: stats.photo_pending > 0,
      startLabel: "继续索引",
      canPause: false,
      canCancel: false,
      canRebuild: stats.photo_total > 0,
    };
  }

  // 6. 模型就绪但尚未索引
  if (stats.photo_total === 0) {
    return {
      kind: "not_indexed",
      badgeText: "待导入照片",
      tone: "muted",
      summary: "离线语义模型已就绪，导入照片后即可建立画面语义索引。",
      detail: null,
      progressPercent: null,
      canDownload: false,
      canStart: false,
      startLabel: "开始索引",
      canPause: false,
      canCancel: false,
      canRebuild: false,
    };
  }

  if (stats.photo_indexed === 0 && stats.photo_pending > 0) {
    return {
      kind: "not_indexed",
      badgeText: "未索引",
      tone: "sky",
      summary: `离线模型已就绪，待为 ${stats.photo_pending} 张照片建立画面索引`,
      detail: "全程本地离线推理，不上传任何照片，可随时暂停或取消。",
      progressPercent: 0,
      canDownload: false,
      canStart: true,
      startLabel: "开始索引",
      canPause: false,
      canCancel: false,
      canRebuild: false,
    };
  }

  // 7. 全部完成 vs 部分索引
  if (stats.photo_pending === 0) {
    return {
      kind: "completed",
      badgeText: "已完成",
      tone: "emerald",
      summary: `已完成 ${stats.photo_indexed}/${stats.photo_total} 张照片的画面语义索引`,
      detail:
        stats.photo_skipped > 0 || stats.photo_failed > 0
          ? `跳过 ${stats.photo_skipped} 张 · 失败 ${stats.photo_failed} 张`
          : `模型 ${status.model_id} v${status.model_version}`,
      progressPercent: 100,
      canDownload: false,
      canStart: false,
      startLabel: "开始索引",
      canPause: false,
      canCancel: false,
      canRebuild: true,
    };
  }

  const pct = calcPercent(stats.photo_indexed, stats.photo_total);
  return {
    kind: "partial",
    badgeText: `已索引 ${pct ?? 0}%`,
    tone: "gold",
    summary: `已索引 ${stats.photo_indexed}/${stats.photo_total} 张，另有 ${stats.photo_pending} 张待补齐`,
    detail:
      stats.photo_skipped > 0 || stats.photo_failed > 0
        ? `跳过 ${stats.photo_skipped} 张 · 失败 ${stats.photo_failed} 张`
        : null,
    progressPercent: pct,
    canDownload: false,
    canStart: true,
    startLabel: "继续索引",
    canPause: false,
    canCancel: false,
    canRebuild: true,
  };
}

export const SEMANTIC_TIER_HIGH = 0.5;
export const SEMANTIC_TIER_MEDIUM = 0.465;

export interface SemanticMatchInfo {
  score: number;
  model_id: string;
  model_version?: number;
  confidence: SemanticConfidence;
  low_confidence: boolean;
  rank?: number | null;
}

/** 根据 Chinese-CLIP RN50 300 张跨相册实测分布，将余弦分映射为高/中/低分档（避免「43% 匹配」误读） */
export function classifySemanticConfidence(
  score: number,
  lowConfidence = false,
): SemanticConfidence {
  if (lowConfidence || !Number.isFinite(score)) return "low";
  if (score >= SEMANTIC_TIER_HIGH) return "high";
  if (score >= SEMANTIC_TIER_MEDIUM) return "medium";
  return "low";
}

export function semanticConfidenceLabel(confidence: SemanticConfidence): string {
  switch (confidence) {
    case "high":
      return "高匹配";
    case "medium":
      return "中匹配";
    case "low":
      return "低匹配";
  }
}

/** 从一条搜索结果的 match_reasons 中提取语义命中信息 */
export function extractSemanticMatch(reasons: readonly MatchReason[]): SemanticMatchInfo | null {
  for (const r of reasons) {
    if (r.kind === "semantic") {
      const lowConfidence = Boolean(r.low_confidence);
      const confidence =
        r.confidence ?? classifySemanticConfidence(r.score, lowConfidence);
      return {
        score: r.score,
        model_id: r.model_id,
        model_version: r.model_version,
        confidence: lowConfidence ? "low" : confidence,
        low_confidence: lowConfidence,
        rank: r.rank ?? null,
      };
    }
  }
  return null;
}

/** 格式化搜索卡片左下角「画面语义分档」徽标文本、色调与悬浮详情（不含误导性百分比） */
export function formatSemanticBadge(match: SemanticMatchInfo): {
  label: string;
  title: string;
  tier: SemanticConfidence;
  tone: "emerald" | "sky" | "amber";
} {
  const tier = match.low_confidence
    ? "low"
    : (match.confidence ?? classifySemanticConfidence(match.score, false));
  const tierLabel = semanticConfidenceLabel(tier);
  const ver = match.model_version ? ` v${match.model_version}` : "";
  const rankPart =
    match.rank != null && match.rank >= 1 ? ` · 语义排序 #${match.rank}` : "";

  if (match.low_confidence) {
    const label =
      match.rank != null && match.rank >= 1 && match.rank <= 3
        ? `最接近 #${match.rank}`
        : "弱相关";
    return {
      label,
      tier: "low",
      tone: "amber",
      title: `画面语义：${tierLabel}（近似候选${rankPart} · 余弦 ${match.score.toFixed(3)} · ${match.model_id}${ver}）`,
    };
  }

  const tone = tier === "high" ? "emerald" : tier === "medium" ? "sky" : "amber";
  const label = tier === "low" ? "弱相关" : tierLabel;
  return {
    label,
    tier,
    tone,
    title: `画面语义：${tierLabel}（余弦 ${match.score.toFixed(3)}${rankPart} · ${match.model_id}${ver}）`,
  };
}

/** 格式化搜索工具栏 / 顶部提示条中的语义状态说明 */
export function describeSemanticQueryStatus(
  status: SemanticQueryStatus,
  semanticText?: string | null,
  lowConfidence = false,
  lowConfidenceReason?: string | null,
): {
  pill: string | null;
  pillTone: "emerald" | "gold" | "amber" | "red" | "muted";
  banner: string | null;
} {
  const kw = semanticText?.trim() || "";
  switch (status.status) {
    case "not_needed":
      return { pill: null, pillTone: "muted", banner: null };
    case "used":
      if (lowConfidence) {
        return {
          pill: "✦ 低置信度近似候选",
          pillTone: "amber",
          banner:
            lowConfidenceReason?.trim() ||
            `库中可能缺少与「${kw}」高度匹配的画面，以下按接近度展示最相近的候选照片。`,
        };
      }
      return {
        pill: `✦ 画面语义 (${status.indexed}/${status.total})`,
        pillTone: "emerald",
        banner: null,
      };
    case "partial_indexed": {
      const partialNote = `当前已有 ${status.indexed}/${status.total} 张照片参与「${kw}」的画面语义检索，其余照片可继续建立索引以提升召回。`;
      if (lowConfidence) {
        const lowNote =
          lowConfidenceReason?.trim() ||
          `已索引照片中缺少与「${kw}」高度匹配的画面，以下为最接近候选。`;
        return {
          pill: `✦ 近似候选 (${status.indexed}/${status.total})`,
          pillTone: "amber",
          banner: `${lowNote} ${partialNote}`,
        };
      }
      return {
        pill: `✦ 语义 ${status.indexed}/${status.total}`,
        pillTone: "gold",
        banner: partialNote,
      };
    }
    case "not_indexed":
      return {
        pill: "语义未索引",
        pillTone: "amber",
        banner: `离线语义模型已就绪，但库内 ${status.total} 张照片尚未建立画面索引；当前仅按文件名/标签关键词检索「${kw}」。`,
      };
    case "model_missing":
      return {
        pill: "模型未就绪",
        pillTone: "amber",
        banner: `离线语义模型未就绪，当前已自动降级为文件名 / 标签 / 地名关键词检索「${kw}」（结构化搜索完全可用）。`,
      };
    case "model_corrupted":
      return {
        pill: "模型损坏",
        pillTone: "red",
        banner: `${status.reason}；已自动关闭语义通道并降级为关键词检索「${kw}」。`,
      };
    case "disabled":
      return {
        pill: "语义已关闭",
        pillTone: "muted",
        banner: `当前已关闭画面语义检索，仅按关键词检索「${kw}」。`,
      };
    case "error":
      return {
        pill: "语义降级",
        pillTone: "red",
        banner: `画面语义检索暂时出错（${status.message}），已自动降级为关键词检索「${kw}」。`,
      };
  }
}
