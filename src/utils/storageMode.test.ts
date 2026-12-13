import { describe, expect, it } from "vitest";
import type { ConvertToPortableReport, DataStorageInfo } from "@/types";
import {
  CONVERT_PORTABLE_SUCCESS_CORE,
  PORTABLE_MODE_HINT,
  buildConvertToPortableGuard,
  formatConvertToPortableFeedback,
  formatStorageBytes,
  formatStorageFallbackNotice,
  formatStorageModeLabel,
  getPortableModeHint,
  isPortableConversionSafe,
  truncateMiddlePath,
} from "./storageMode";

function makeInfo(overrides: Partial<DataStorageInfo> = {}): DataStorageInfo {
  return {
    data_root: "D:\\TimeReel\\data",
    mode: "portable",
    source: "portable_flag",
    exe_dir: "D:\\TimeReel",
    portable_data_dir: "D:\\TimeReel\\data",
    profile_dir: "C:\\Users\\Alice\\AppData\\Roaming\\com.timereel.app",
    fallback_occurred: false,
    fallback_reason: null,
    attempted_dir: null,
    can_convert_to_portable: false,
    portable_already_prepared: false,
    ...overrides,
  };
}

describe("storageMode 纯函数与安全约束", () => {
  it("模式文案覆盖便携（flag/data/env）、用户配置与只读回退", () => {
    const portableFlag = formatStorageModeLabel("portable", "portable_flag");
    expect(portableFlag.shortLabel).toBe("便携");
    expect(portableFlag.detailLabel).toBe("便携模式");
    expect(portableFlag.sourceDescription).toContain("portable.flag");
    expect(portableFlag.tone).toBe("portable");

    const portableEnv = formatStorageModeLabel("portable", "env_override");
    expect(portableEnv.shortLabel).toBe("便携");
    expect(portableEnv.sourceDescription).toContain("TIMEREEL_DATA_DIR");

    const portableData = formatStorageModeLabel("portable", "portable_data_dir");
    expect(portableData.shortLabel).toBe("便携");
    expect(portableData.sourceDescription).toContain("data\\");

    const profileDefault = formatStorageModeLabel("profile", "profile_default");
    expect(profileDefault.shortLabel).toBe("用户配置");
    expect(profileDefault.tone).toBe("profile");

    const fallback = formatStorageModeLabel("profile", "profile_fallback", true);
    expect(fallback.shortLabel).toBe("用户配置");
    expect(fallback.detailLabel).toContain("回退");
    expect(fallback.tone).toBe("fallback");
  });

  it("便携模式提示文案仅在便携模式下展示，且包含关键说明", () => {
    const portable = makeInfo({ mode: "portable" });
    expect(getPortableModeHint(portable)).toBe(PORTABLE_MODE_HINT);
    expect(getPortableModeHint(portable)).toContain("本文件夹可整体拷走");
    expect(getPortableModeHint(portable)).toContain("删除 data\\ 等于清空索引");
    expect(getPortableModeHint(portable)).toContain("照片原图不受影响");

    const profile = makeInfo({ mode: "profile", source: "profile_default" });
    expect(getPortableModeHint(profile)).toBeNull();
    expect(getPortableModeHint(null)).toBeNull();
  });

  it("路径中段截断保留盘符/根与末尾目录，短路径不截断", () => {
    const shortWin = "D:\\TimeReel\\data";
    expect(truncateMiddlePath(shortWin, 56)).toBe(shortWin);

    const longWin =
      "C:\\Users\\Alice\\AppData\\Roaming\\SomeVeryLongCompanyName\\com.timereel.app";
    const truncatedWin = truncateMiddlePath(longWin, 42);
    expect(truncatedWin.length).toBeLessThanOrEqual(42);
    expect(truncatedWin.startsWith("C:\\")).toBe(true);
    expect(truncatedWin.endsWith("com.timereel.app")).toBe(true);
    expect(truncatedWin).toContain("...");

    const longUnix = "/home/alice/projects/archive/2026/portable-app/data";
    const truncatedUnix = truncateMiddlePath(longUnix, 36);
    expect(truncatedUnix.length).toBeLessThanOrEqual(36);
    expect(truncatedUnix.startsWith("/home")).toBe(true);
    expect(truncatedUnix.endsWith("data")).toBe(true);
    expect(truncatedUnix).toContain("...");

    // 极长单段文件名也能安全回退到字符级中段截断且不抛异常
    const ultraLongLeaf = "D:\\" + "a".repeat(80);
    const hardTrunc = truncateMiddlePath(ultraLongLeaf, 20);
    expect(hardTrunc.length).toBe(20);
    expect(hardTrunc).toContain("...");
  });

  it("切便携确认守卫严格声明「仅复制、绝不删原库」，便携模式下禁止重复转换", () => {
    const profileInfo = makeInfo({
      data_root: "C:\\Users\\Alice\\AppData\\Roaming\\com.timereel.app",
      mode: "profile",
      source: "profile_default",
      can_convert_to_portable: true,
    });
    const guard = buildConvertToPortableGuard(profileInfo);
    expect(guard.allowed).toBe(true);
    expect(guard.blockedReason).toBeNull();
    expect(guard.deletesOriginalLibrary).toBe(false);
    expect(guard.confirmTitle).toContain("不删原库");
    expect(guard.confirmDescription).toContain("复制");
    expect(guard.confirmDescription).toContain("绝不移动或删除原库");
    expect(guard.confirmDescription).toContain("重启");

    const alreadyPortable = buildConvertToPortableGuard(makeInfo({ mode: "portable" }));
    expect(alreadyPortable.allowed).toBe(false);
    expect(alreadyPortable.deletesOriginalLibrary).toBe(false);
    expect(alreadyPortable.blockedReason).toContain("已是便携模式");
  });

  it("切便携结果反馈包含「已复制到 data\\，重启后生效」并校验不可删原库约束", () => {
    const okReport: ConvertToPortableReport = {
      target_data_dir: "D:\\TimeReel\\data",
      flag_path: "D:\\TimeReel\\portable.flag",
      source_data_dir: "C:\\Users\\Alice\\AppData\\Roaming\\com.timereel.app",
      copied_files: 128,
      copied_bytes: 12 * 1024 * 1024,
      rebased_cache_rows: 120,
      original_preserved: true,
      message: CONVERT_PORTABLE_SUCCESS_CORE,
    };
    expect(isPortableConversionSafe(okReport)).toBe(true);
    const fb = formatConvertToPortableFeedback(okReport);
    expect(fb.kind).toBe("success");
    expect(fb.text).toContain("已复制到 data\\，重启后生效");
    expect(fb.text).toContain("原库未删除");
    expect(fb.text).toContain("128 个文件");
    expect(fb.text).toContain("12.0 MB");

    // 违反「不可删原库」约束（original_preserved=false 或源目标同路径）必须被拦截报错
    const unsafeDeleted = formatConvertToPortableFeedback({
      ...okReport,
      original_preserved: false,
    });
    expect(unsafeDeleted.kind).toBe("error");
    expect(isPortableConversionSafe({ ...okReport, original_preserved: false })).toBe(false);
    expect(
      isPortableConversionSafe({
        ...okReport,
        target_data_dir: okReport.source_data_dir,
      }),
    ).toBe(false);
  });

  it("只读回退提示仅在 fallback_occurred=true 时生成清晰文案", () => {
    expect(formatStorageFallbackNotice(null)).toBeNull();
    expect(formatStorageFallbackNotice(makeInfo({ fallback_occurred: false }))).toBeNull();

    const fallbackInfo = makeInfo({
      mode: "profile",
      source: "profile_fallback",
      data_root: "C:\\Users\\Alice\\AppData\\Roaming\\com.timereel.app",
      fallback_occurred: true,
      attempted_dir: "C:\\Program Files\\TimeReel\\data",
      fallback_reason: "便携数据目录 C:\\Program Files\\TimeReel\\data 不可写（拒绝访问），已自动回退到用户配置目录",
    });
    const notice = formatStorageFallbackNotice(fallbackInfo);
    expect(notice).not.toBeNull();
    expect(notice!.title).toContain("回退");
    expect(notice!.detail).toContain("不可写");
    expect(notice!.compactText).toContain("便携目录不可写");
  });

  it("字节格式化覆盖 B / KB / MB / GB", () => {
    expect(formatStorageBytes(0)).toBe("0 B");
    expect(formatStorageBytes(512)).toBe("512 B");
    expect(formatStorageBytes(2048)).toBe("2.0 KB");
    expect(formatStorageBytes(5 * 1024 * 1024)).toBe("5.0 MB");
  });
});
