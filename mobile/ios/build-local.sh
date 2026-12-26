#!/bin/bash
# 本机构建 / 测试脚本（GitHub 直连过慢时的替代路径）。
#
# 用法：
#   mobile/ios/build-local.sh build          # 模拟器 Debug 构建
#   mobile/ios/build-local.sh test           # 模拟器跑 XCUITest
#   mobile/ios/build-local.sh mirrors        从 codeload tarball 重建 build/mirrors（依赖版本见下）
#
# 原理：Xcode 对 GitHub 做全量 mirror clone（GRDB 11 万对象）在本机网络下会卡死；
# 改为按 tag 下载 tarball 生成仅含该 tag 的本地裸仓库，再用 git insteadOf（仅通过环境变量，
# 不改全局配置）把 SPM 的 fetch 重定向到本地镜像。CI 与网络正常的机器直接用
# `xcodegen generate && xcodebuild` 即可，不需要本脚本。
# 注意：镜像生成的 revision 与上游不同，首次使用需清掉 SwiftPM 的指纹登记：
#   rm ~/Library/org.swift.swiftpm/security/fingerprints/{demark,grdb.swift,swift-concurrency-extras,swiftui-math,textual}-*.json
set -euo pipefail
cd "$(dirname "$0")"
MIRRORS="$PWD/build/mirrors"
DEST='platform=iOS Simulator,id=BB8758F4-E69A-490C-8FE5-0590A3E6210F'

mirrors() {
  mkdir -p "$MIRRORS"
  while read -r name repo tag; do
    d=$(mktemp -d)
    curl -sL --http1.1 -m 600 "https://codeload.github.com/$repo/tar.gz/refs/tags/$tag" | tar -xz -C "$d" --strip-components=1
    git -C "$d" init -q && git -C "$d" add -A
    git -C "$d" -c user.name=x -c user.email=x@x commit -qm "$tag"
    git -C "$d" tag "${tag#v}"
    # 上游 bug 的本地补丁（见 patches/）：有补丁时另打 patch 号 +1 的 tag，上游 tag 保持原样；
    # project.yml 固定到补丁版。SPM 不允许同一 version 换 revision，所以不能复用上游 tag。
    for p in patches/"$name"*.patch; do
      [ -e "$p" ] || continue
      git -C "$d" apply "$PWD/$p" && git -C "$d" add -A
      git -C "$d" -c user.name=x -c user.email=x@x commit -qm "$tag + $(basename "$p")"
      tag="${tag%.*}.$((${tag##*.} + 1))"
      git -C "$d" tag "$tag"
    done
    rm -rf "$MIRRORS/$name.git" && git clone -q --bare "$d" "$MIRRORS/$name.git"
    rm -rf "$d"; echo "mirror $name ${tag#v}"
  done <<'EOF'
GRDB groue/GRDB.swift v7.7.1
textual gonzalezreal/textual 0.5.0
swiftui-math gonzalezreal/swiftui-math 0.1.0
swift-concurrency-extras pointfreeco/swift-concurrency-extras 1.4.3
Demark steipete/Demark v1.2.2
EOF
}

if [ "${1:-build}" = mirrors ]; then mirrors; exit 0; fi

if [ -d "$MIRRORS" ]; then
  i=0
  while read -r name url; do
    export "GIT_CONFIG_KEY_$i=url.$MIRRORS/$name.git.insteadOf" "GIT_CONFIG_VALUE_$i=$url"; i=$((i + 1))
  done <<'EOF'
GRDB https://github.com/groue/GRDB.swift
textual https://github.com/gonzalezreal/textual
swiftui-math https://github.com/gonzalezreal/swiftui-math
swift-concurrency-extras https://github.com/pointfreeco/swift-concurrency-extras
Demark https://github.com/steipete/Demark
EOF
  export GIT_CONFIG_COUNT=$i
fi

# 根目录 Package.resolved 记录上游真实 revision（CI 用）。镜像构建会改写工作区里的那份，
# 所以构建前移除，构建后把根目录这份放回去。
RES=Leanote.xcodeproj/project.xcworkspace/xcshareddata/swiftpm/Package.resolved
xcodegen generate >/dev/null && rm -f "$RES"
restore() { mkdir -p "$(dirname "$RES")"; cp Package.resolved "$RES"; }
trap restore EXIT
case "${1:-build}" in
  build) ACTION=build ;;
  test) ACTION="test -only-testing:LeanoteTests -only-testing:LeanoteUITests" ;;
  *) echo "unknown action: $1" >&2; exit 2 ;;
esac
# 契约测试的对端：fake-server 独立进程（模拟器与 Mac 共享 127.0.0.1）。
if [ "$ACTION" != build ]; then
  # FAKE_NOTE_FILE：用指定文件的 markdown 覆盖 n2「Swift shell」的正文，复现某篇笔记的渲染问题。
  cargo run -q -p leanote-fakeserver --bin fake-server -- --port 18099 ${FAKE_NOTE_FILE:+--note-file "$FAKE_NOTE_FILE"} >/dev/null 2>&1 &
  FAKE_PID=$!
  trap 'kill $FAKE_PID 2>/dev/null; restore' EXIT
  # cargo 可能要先编译；等端口能连上再跑测试
  for _ in $(seq 1 120); do nc -z 127.0.0.1 18099 2>/dev/null && break; sleep 0.5; done
fi
# shellcheck disable=SC2086
xcodebuild -project Leanote.xcodeproj -scheme Leanote -configuration Debug -sdk iphonesimulator \
  -destination "$DEST" -derivedDataPath build $ACTION 2>&1 | grep -E 'error|warning: .*/(App|Features|Sync|Store|Resources|Tests|UITests)/|BUILD|TEST|Test Case|Test Suite|does not match|✘|✔'
