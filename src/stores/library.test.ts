import { beforeEach, describe, expect, it, vi } from "vitest";
import * as api from "@/services/api";
import { useLibrary } from "./library";
import type { TagWithCount } from "@/types";

vi.mock("@/services/api", async () => {
  return {
    listAllPhotos: vi.fn(),
    getStats: vi.fn(),
    listLibraryFolders: vi.fn(),
    getLibraryPath: vi.fn(),
    listTagsWithCounts: vi.fn(),
    deleteTag: vi.fn(),
    rebuildThumbnails: vi.fn(),
    inspectStaleThumbnails: vi.fn(),
  };
});

function makeTag(id: number, name: string, photo_count = 3): TagWithCount {
  return { id, name, kind: "custom", color: null, photo_count };
}

describe("useLibrary tag filter state", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    useLibrary.setState({
      tags: [makeTag(1, "旅行"), makeTag(2, "夜景"), makeTag(3, "人像")],
      activeTagId: null,
      activeTagIds: [],
      tagFilterMode: "and",
      tagLastUsedAt: {},
      tagsRevision: 0,
    });
  });

  it("单选点击选中，再点同一标签取消，并记录 lastUsedAt", () => {
    const { toggleTagFilter } = useLibrary.getState();

    toggleTagFilter(1, false);
    expect(useLibrary.getState().activeTagIds).toEqual([1]);
    expect(useLibrary.getState().activeTagId).toBe(1);
    expect(useLibrary.getState().tagLastUsedAt[1]).toBeGreaterThan(0);

    // 再次点击同一标签取消筛选
    toggleTagFilter(1, false);
    expect(useLibrary.getState().activeTagIds).toEqual([]);
    expect(useLibrary.getState().activeTagId).toBeNull();
  });

  it("Ctrl/⌘ 多选支持追加、取消单个，以及 与/或 切换和一键清除", () => {
    const store = useLibrary.getState();

    store.toggleTagFilter(1, false);
    store.toggleTagFilter(2, true);
    store.toggleTagFilter(3, true);
    expect(useLibrary.getState().activeTagIds).toEqual([1, 2, 3]);
    expect(useLibrary.getState().activeTagId).toBe(1);
    expect(useLibrary.getState().tagLastUsedAt[3]).toBeGreaterThan(
      useLibrary.getState().tagLastUsedAt[2],
    );

    // 再次 Ctrl+点击已选标签 2 将其移除
    store.toggleTagFilter(2, true);
    expect(useLibrary.getState().activeTagIds).toEqual([1, 3]);

    // 切换 与/或 模式
    expect(useLibrary.getState().tagFilterMode).toBe("and");
    store.toggleTagFilterMode();
    expect(useLibrary.getState().tagFilterMode).toBe("or");

    // 清除筛选
    store.clearTagFilter();
    expect(useLibrary.getState().activeTagIds).toEqual([]);
    expect(useLibrary.getState().activeTagId).toBeNull();
  });

  it("删除当前筛选的标签后自动回到全部照片并刷新列表", async () => {
    vi.mocked(api.deleteTag).mockResolvedValueOnce(undefined);
    vi.mocked(api.listTagsWithCounts).mockResolvedValueOnce([
      makeTag(2, "夜景"),
      makeTag(3, "人像"),
    ]);

    useLibrary.getState().filterByTag(1);
    await useLibrary.getState().deleteTag(1);

    expect(api.deleteTag).toHaveBeenCalledWith(1);
    expect(api.listTagsWithCounts).toHaveBeenCalledTimes(1);
    expect(useLibrary.getState().activeTagIds).toEqual([]);
    expect(useLibrary.getState().activeTagId).toBeNull();
    expect(useLibrary.getState().tagLastUsedAt[1]).toBeUndefined();
    expect(useLibrary.getState().tags.map((t) => t.id)).toEqual([2, 3]);
    expect(useLibrary.getState().tagsRevision).toBe(1);
  });

  it("refresh 通过 listAllPhotos 拉取全库照片并同步状态", async () => {
    const samplePhotos = [
      {
        id: 10,
        file_path: "/lib/a.jpg",
        file_name: "a.jpg",
        width: 1600,
        height: 1200,
        taken_at: 1700000000,
        thumb_path: "/thumbs/a.jpg",
        decode_status: "ok" as const,
        is_favorite: false,
      },
    ];
    vi.mocked(api.listAllPhotos).mockResolvedValueOnce(samplePhotos);
    vi.mocked(api.getStats).mockResolvedValueOnce({
      photo_count: 1,
      video_skipped: 0,
      earliest_taken_at: 1700000000,
      latest_taken_at: 1700000000,
    });
    vi.mocked(api.listLibraryFolders).mockResolvedValueOnce([]);
    vi.mocked(api.getLibraryPath).mockResolvedValueOnce("/lib");
    vi.mocked(api.listTagsWithCounts).mockResolvedValueOnce([makeTag(1, "旅行")]);

    await useLibrary.getState().refresh();

    expect(api.listAllPhotos).toHaveBeenCalledTimes(1);
    expect(useLibrary.getState().photos).toEqual(samplePhotos);
    expect(useLibrary.getState().libraryPath).toBe("/lib");
  });

  it("rebuildThumbnails 完成后递增 thumbCacheRevision 并立刻刷新列表", async () => {
    useLibrary.setState({ thumbCacheRevision: 0, lastThumbRefreshedAt: null });
    vi.mocked(api.rebuildThumbnails).mockResolvedValueOnce({
      rebuilt: 12,
      failed: 0,
      still_stale: 1,
      missing_source: 1,
      cleaned_old_files: 12,
      failures: [],
    });
    vi.mocked(api.listAllPhotos).mockResolvedValueOnce([]);
    vi.mocked(api.getStats).mockResolvedValueOnce({
      photo_count: 905,
      video_skipped: 0,
      earliest_taken_at: null,
      latest_taken_at: null,
      offline_count: 50,
    });
    vi.mocked(api.listLibraryFolders).mockResolvedValueOnce([]);
    vi.mocked(api.getLibraryPath).mockResolvedValueOnce("D:\\Photos");
    vi.mocked(api.listTagsWithCounts).mockResolvedValueOnce([]);
    vi.mocked(api.inspectStaleThumbnails).mockResolvedValueOnce({
      total_checked: 905,
      stale_count: 1,
      rebuildable_count: 0,
      missing_source_count: 1,
      outdated_version_count: 1,
      undersized_count: 0,
      missing_cache_count: 0,
    });

    await useLibrary.getState().rebuildThumbnails();

    expect(useLibrary.getState().thumbCacheRevision).toBe(1);
    expect(useLibrary.getState().lastThumbRefreshedAt).not.toBeNull();
    expect(api.listAllPhotos).toHaveBeenCalledTimes(1);
  });
});
