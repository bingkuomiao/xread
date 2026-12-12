# 内置 ffmpeg 二进制来源说明

XRead 后端有两处功能依赖 ffmpeg：

- **m3u8 视频下载**（`src/api/handlers/video_download.rs`）：把 HLS 流合并转码为单个 mp4，并用 `-progress pipe:1` 解析真实进度；
- **AVIF / HEIC 封面转码**（`src/util/image_compat.rs`）：把阅读器无法解码的封面/图片转成 JPEG，失败时降级返回原始字节。

两处共用同一个 ffmpeg 二进制，定位规则一致：优先取**可执行文件同目录**的 `ffmpeg-{arch}`，其次取同目录 `ffmpeg/{arch}/ffmpeg`，最后回退系统 `PATH` 中的 `ffmpeg`。其中 `arch` 为 `amd64`（x86_64）或 `arm64`（aarch64）。

> **为什么仓库里没有这两个二进制？**
> `ffmpeg-amd64`（166 MiB）与 `ffmpeg-arm64`（99 MiB）单个文件都超过 GitHub 的 100 MB 硬性上限，无法随源码仓库分发；它们属于构建产物，也不应进 git 历史。
>
> **获取顺序（务必遵守）**：
> 1. **首选**从资料库 `XRead3 / xread-ffmpeg` 目录取已归档副本（见 1.1）——本环境访问 GitHub Release 很慢，且上游 `/latest/` 会滚动更新，归档副本是已验证可用的确定版本；
> 2. 仅在资料库不可用时，才按 1.2 从上游 BtbN 重新下载，并重新校验。
>
> 打包工程（xread-fpk）出包时会自行放置；未找到内置 ffmpeg 时，上述功能降级为依赖目标系统已安装的 `ffmpeg`。

## 1. 获取途径

### 1.1 首选：资料库归档副本（XRead3 / xread-ffmpeg）

资料库 `XRead3` 空间下的 **`xread-ffmpeg`** 文件夹保存了两个二进制的归档副本，以及本说明的副本。文件为原始 ELF、无压缩，下载后可直接使用。

| 文件 | 资料库节点 ID | 大小 | 字节数 |
| --- | --- | --- | --- |
| `ffmpeg-amd64` | `mKKTXjC5GXDzToqAVwbqTm` | 166 MiB | 173,616,232 |
| `ffmpeg-arm64` | `DjWJotieH7VVumaJnsaM44` | 99 MiB | 103,770,784 |

- 文件夹节点 ID：`7WBJZM1snnksSJDO3Ou0ht`（空间 `1TQJsLFw9JPb97ZsD2VBPd`）
- 同一空间 `XRead2.0` 文件夹内另有一份等价备份（`svWeoAl62xZYojRSPbca9A` / `uu9xFOtoBgdAjrNfSkZpCB`），字节完全一致，可互为兜底。
- 内部资料库，无公开访问权限；取用需在客户端内打开对应空间，或由维护者用资料库工具导出。**不要把节点链接写进公开文档/工单**，按节点 ID 定位即可。

取用后必须核对校验值（见第 2 节），与本表一致才放置。

### 1.2 备选：上游 BtbN/FFmpeg-Builds

两个二进制均取自开源项目 **[BtbN/FFmpeg-Builds](https://github.com/BtbN/FFmpeg-Builds)** 的 `latest` Release —— FFmpeg 官方代码的高频自动构建，GPL 授权，`--enable-gpl`。

| 文件 | 对应 Release 资产 | 内嵌版本 | 架构 |
| --- | --- | --- | --- |
| `ffmpeg-amd64` | `ffmpeg-master-latest-linux64-gpl.tar.xz` | `N-124111-g9e90fa505e-20260427`（2026-04-27 master 快照） | x86_64 |
| `ffmpeg-arm64` | `ffmpeg-master-latest-linuxarm64-gpl.tar.xz` | `n7.1.5-20260723`（2026-07-23 快照） | aarch64 / armv8-a |

直链（`/latest/` 固定指向最近一次成功构建，内容会滚动更新）：

```
https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/ffmpeg-master-latest-linux64-gpl.tar.xz
https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/ffmpeg-master-latest-linuxarm64-gpl.tar.xz
```

关键编译配置（两个二进制关键项一致，完整列表以 `-version` 输出为准）：`--prefix=/ffbuild/prefix`、`--enable-gpl --enable-version3`、**`--enable-openssl`（HTTPS / HLS 下载必需，两者均已确认包含）**、`--enable-libaom --enable-libdav1d --enable-libvpx --enable-libopus`，编译器 `gcc 15.2.0 (crosstool-NG 1.28.0.23_185f348)`。注意：两个二进制**均未启用 libx264/libx265**（`--disable-libx264 --disable-libx265`），视频下载走流复制/重封装，不需要 H.264 软编。

链接方式：**动态链接 glibc**（ELF `dynamically linked`，依赖 glibc / libgcc_s），第三方库全部静态。要求目标系统具备 glibc 运行时；飞牛 fnOS 与 WSL2 均满足。**不是** musl 全静态版，也不依赖目标机是否安装 ffmpeg。

> 历史上曾尝试 [johnvansickle.com](https://johnvansickle.com/ffmpeg/) 的静态版（7.0.2-static），但其转码时触发 SIGSEGV，且 TLS 后端为 gnutls，与部分 m3u8 源不兼容，已弃用。旧 arm64 备份保留为 `ffmpeg-arm64.gnutls.bak`，不参与打包。最终统一采用上表的 BtbN / openssl 版。

## 2. 校验值

获取后务必校验，与下表一致再放置（SHA-256 为主，MD5 便于与归档记录快速比对）：

```
# SHA-256
ce081b99e8f2cd4d229bf89f2d12060032ea47ce7108c736b5e30542386b25c0  ffmpeg-amd64
9af3811f51382584f3d8c953bcfc79e9ff2b4102c656fd11130aeaacd21755be  ffmpeg-arm64

# MD5
fb0d1192023d6a6ec745fd294c77e886  ffmpeg-amd64
bd90ae76557cf5f2cedf5185e3442f49  ffmpeg-arm64
```

> 上面这组哈希对应当前归档的这两个具体文件（资料库归档副本、`xread-fpk/backend/ffmpeg/`、已发布 fpk 包内 `bin/` 三处字节完全一致，已实测核对）。
> 若按 1.2 从上游 `/latest/` 重新下载，**新下载的字节与上表不同是正常的**；只要满足「BtbN GPL 构建 + `--enable-openssl`」即可用于本功能，但需要同步更新本表与资料库归档，避免版本漂移。

## 3. 获取与放置

### 方式 A（推荐）：从资料库取归档副本

```bash
# 1) 在资料库 XRead3 / xread-ffmpeg 取 ffmpeg-amd64、ffmpeg-arm64（按节点 ID 定位）
#    文件名即 ffmpeg-amd64 / ffmpeg-arm64，无需解包

# 2) 核对校验值
sha256sum ffmpeg-amd64 ffmpeg-arm64
# 应与第 2 节一致：ce081b99… / 9af3811f…

# 3) 放到后端可执行文件同目录
cp ffmpeg-amd64 /path/to/xread/ffmpeg-amd64
cp ffmpeg-arm64 /path/to/xread/ffmpeg-arm64
chmod +x /path/to/xread/ffmpeg-*
```

打包工程用同样的方式放在 `xread-fpk/backend/ffmpeg/ffmpeg-$ARCH`，`build.sh` 会自动复制到产物 `bin/`。

### 方式 B（备选）：从上游下载

以 amd64 为例：

```bash
# 1) 下载
curl -fL -o /tmp/ff-amd64.tar.xz \
  https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/ffmpeg-master-latest-linux64-gpl.tar.xz

# 2) 解包取出 bin/ffmpeg
mkdir -p /tmp/ff && tar -xf /tmp/ff-amd64.tar.xz -C /tmp/ff
FF64=$(find /tmp/ff -type f -path '*/bin/ffmpeg' | head -1)

# 3) 放到后端可执行文件同目录，命名为 ffmpeg-amd64（arm64 同理命名为 ffmpeg-arm64）
cp "$FF64" /path/to/xread/ffmpeg-amd64
sha256sum /path/to/xread/ffmpeg-amd64
```

放置后无需额外配置；后端按前述规则自动定位。

## 4. 运行时校验

```bash
# amd64（本机可执行）
./ffmpeg-amd64 -version | head -1
./ffmpeg-amd64 -protocols 2>&1 | grep -iE 'https|tls'   # 必须包含 https

# arm64（需 qemu-aarch64-static 或 arm64 主机）
qemu-aarch64-static -L /usr/aarch64-linux-gnu ./ffmpeg-arm64 -version 2>&1 | head -1
```

视频下载接口还提供 ffmpeg 可用性探测（见 API 文档中的「视频下载」章节），可用于运维排查。若未放置内置二进制且系统 PATH 也没有 ffmpeg，视频下载与 AVIF/HEIC 转码功能将不可用，其余阅读功能不受影响。

## 5. 参考

- BtbN/FFmpeg-Builds：<https://github.com/BtbN/FFmpeg-Builds>
- 版本/配置以二进制内嵌信息为准：`ffmpeg -version`（amd64）、`strings ffmpeg-arm64 | grep 'configuration:'`（arm64 无法本机执行时）。
- 资料库归档：`XRead3 / xread-ffmpeg`（首选来源，见 1.1）。
- 打包工程（xread-fpk）中的集成位置：`build.sh`（`backend/ffmpeg/ffmpeg-$ARCH` → 产物 `bin/ffmpeg-$ARCH`）、`scripts/build-wsl2-package.sh`（→ WSL2 包 `bin/`）。
