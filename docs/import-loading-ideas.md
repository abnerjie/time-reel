# 导入等待界面：三个方向 + 参考资料

面向 `src/pages/Onboarding.tsx` 第 99–117 行那段「按钮 + 细进度条 + 一行文件名」。
现有效果：金色细条 + 一行 `67/892 · IMG_0816.HEIC`。问题不在丑，而在**十分钟的等待里它不会变化出任何信息量**：没有速率、没有剩余时间、卡住时和正常时长得一样。

样机（可在浏览器里看实际动画）：`docs/import-loading-demo.html`

---

## 方案 A｜胶片跑带（推荐）

进度条本身就是一节 35mm 胶片：

- 上下两排齿孔一直在跑（`repeating-linear-gradient` + `translateX` 循环，纯 CSS）；
- 已索引的部分「显影」成金色帧，未索引的部分是暗格；
- 片头位置一道金色竖线 + 轻微闪烁（`steps()` 抖动），表示"正在经过这一帧"；
- 右侧小字 `LET YOUR MEMORIES ROLL` 保留品牌语。

为什么选它：**和产品本身同源**（"映卷 / Let Your Memories Roll" 已经是胶片隐喻），不是外挂一个卡通角色；并且它天然是确定性的进度条 —— 金色长度 = 真实百分比，动画只负责"活着"的质感，不会像纯 spinner 那样骗人。

阶段二可加：索引完一张就往条上贴一格真实缩略图（需要把 `thumbs://progress` 生成的缩略图按 done 顺序喂进来，见下）。

## 方案 B｜片头倒计时（只用于"不知道总数"阶段）

老式胶片片头：十字线 + 划圆扫描 + 3-2-1 数字。**只在扫目录、切卷这种几秒的过渡里用**，一旦拿到 `total` 就切成方案 A。十分钟的倒计时会让人想关机。

## 方案 C｜毛毛虫啃胶片（你提的那个）

一节一节蠕动的身体 + 眨眼 + 触角摆动 + 身后被"啃过"的金线和碎屑。

优点是可爱、指代清楚（它在吃你的照片）；代价是和影院主题有点跳，且容易被理解成装饰而不是进度。如果要做，建议做成**可选皮肤**（设置里一个开关），不设为默认。

---

## 比动画更影响"等待感"的三件事

1. **速率 + 剩余时间**：`128/892 · 3.4 张/秒 · 约剩 3 分 44 秒`。
   用最近 30 秒的滑动平均，不要用累计平均——后者在"前面快后面慢"时会给出越来越离谱的估计。
2. **停滞检测**：超过约 8 秒 `done` 没变，就把文案换成"正在读取大文件…"，并让片头光点做呼吸。静止 = 卡死，这是等待界面最主要的差评来源。
3. **可离开**：允许最小化继续跑，完成时系统通知。微软 UX 指南明确写了超过两分钟的任务应告知用户可以去干别的，而不是把窗口扣住。

> 顺带一条反例：微软指南也说「不要用动画去伪造进度」——所以动画必须挂在真实 `done/total` 上，不能自己匀速跑。

---

## 参考资料

画廊 / 可直接抄的代码（都是纯 CSS，无依赖）：

- https://css-loaders.com —— 600+ 单元素 CSS loader，点一下复制 CSS，找灵感最快
- https://uiverse.io/loaders —— 1200+ 社区 loader（Tailwind 版也有，和本项目技术栈一致）
- https://github.com/vineethtrv/css-loader —— 单标签 CSS loader 库
- https://www.aicssanimations.com/directory/Border-Animations/film-strip-border —— **胶片齿孔滚动的完整 CSS**（含 `prefers-reduced-motion` 兜底），方案 A 的齿孔直接照这个改
- https://www.aicssanimations.com/directory/Loaders/film-leader-countdown —— 片头倒计时（十字线 + 划圆 + 数字），方案 B 的原型
- https://library.aimran.es/blocks/uv-ld-film-leader —— 另一个胶片片头实现，参数化颜色/尺寸/速度

规范（判断"该不该做"而不是"怎么做"）：

- https://docs.microsoft.com/en-us/windows/desktop/uxguide/progress-bars —— 确定性 vs 不确定性、两分钟规则、不要用动画假装进度
- https://developer.apple.com/design/human-interface-guidelines/progress-indicators —— 同类，强调"不确定就立刻切成确定"

动画运行时（评估后**不推荐**）：

- Lottie（lottie-web ≈ 250KB JS）与 Rive（webgl2 运行时 ≈ 1MB）都能做更精致的动效，但为一个进度条引入运行时、外加 `.json/.riv` 资源，收益不抵成本。纯 CSS 已经够用，且零维护。

---

## 实施成本（阶段一：约 1–1.5 小时，只动前端）

- 新增 `src/components/FilmStripProgress.tsx`（约 90 行：3 个 div + CSS keyframes）
- `Onboarding.tsx` 把第 99–117 行换掉，保留原有 `aria-live="polite"` 与 `formatProgressPercent`
- 新增 `src/utils/scanEta.ts`：环形缓冲存最近 30 秒 `(t, done)` 采样，输出 `rate` / `eta` / `stalled`
- **不需要改 Rust**：`ScanProgress { total, done, current }` 已经够了（时间戳在前端采）
- 兜底：`prefers-reduced-motion` 时只保留金色长度变化，关掉齿孔滚动与闪烁
- 阶段二（可选）：条上贴真实缩略图 —— 需要把缩略图路径随 `scan://progress` 一起发，或事后从 thumbs 表按 done 顺序取

## 风险

- 齿孔 + 闪烁在低端机上有 GPU 合成开销：都用 `transform`/`opacity` 动画，不要动 `width`
- 进度条从"细线"变成 46px 高，会让 Onboarding 卡片整体变高；现有 `max-w-md` 面板需要顺手加一点内边距

---

## 落地实现（2026-12-13，可插拔）

```
src/components/importProgress/
  types.ts                 ImportVisualProps —— 唯一契约
  registry.tsx             注册表 + DEFAULT_IMPORT_VISUAL_ID + 未知 id 回落
  ImportProgress.tsx       唯一入口组件
  FilmStripProgress.tsx    A 胶片跑带（默认）
  CaterpillarProgress.tsx  C 毛毛虫啃胶片（备选）
  PlainBarProgress.tsx     改造前的老细条（兜底）
  registry.test.ts         守住"默认 id 存在 / id 唯一 / 未知 id 回落"
src/styles/import-progress.css   全部关键帧，含 prefers-reduced-motion
```

页面里只有一句 `<ImportProgress percent={percent} progress={progress} />`（`Onboarding.tsx`、`SettingsPage.tsx` 都是）。

**换样式**：改 `registry.tsx` 里的 `DEFAULT_IMPORT_VISUAL_ID` 一行；或临时在调用处传 `visualId="caterpillar"`。

**加新样式**：抄一个 `*Progress.tsx` 实现 `ImportVisualProps`（只需要 `percent` 和 `progress`），在注册表数组里加一行。CSS 用 `ip-` 前缀新开一段就行，样式互不影响。

**预览**：`npm run dev` 后打开 `/harness.html`（`?unknown=1` 看"总数未知"状态），三种样式并列跑，不进构建产物。

`ImportVisualProps` 里已经预留 `rate / etaSeconds / stalled` 三个字段，等做速率与停滞检测时直接往里填，不用改接口。

