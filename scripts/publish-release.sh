#!/usr/bin/env bash
set -euo pipefail

assets=${1:?expected directory containing complete release}
repo=${GITHUB_REPOSITORY:?missing release repository}
version=${V2DPI_VERSION:?missing version}
tag="v$version"
source=${GITHUB_SHA:?missing push commit}
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ && $source =~ ^[a-f0-9]{40}$ ]]
[[ $repo =~ ^[A-Za-z0-9.-]+/[A-Za-z0-9_.-]+$ ]]
owner=${repo%/*}
name=${repo#*/}
source_marker="<!-- V2DPI build $GITHUB_REPOSITORY@$source -->"

# Query once while holding the publication concurrency lock. A slower build can
# publish its release after a newer version without moving the update channel back.
state=$(gh api graphql -f owner="$owner" -f name="$name" -f tag="$tag" -f ref="refs/tags/$tag" -f query='
  query($owner: String!, $name: String!, $tag: String!, $ref: String!) {
    repository(owner: $owner, name: $name) {
      ref(qualifiedName: $ref) { name }
      latestRelease { tagName }
      release(tagName: $tag) { isDraft description }
    }
  }')
repo_state=$(jq -ec '.data.repository' <<<"$state")
if jq -e '.release != null' <<<"$repo_state" >/dev/null; then
  jq -e --arg marker "$source_marker" '.release.description | contains($marker)' <<<"$repo_state" >/dev/null || {
    echo "Release $tag belongs to a different source build" >&2
    exit 1
  }
  if jq -e '.release.isDraft == false' <<<"$repo_state" >/dev/null; then
    echo "Release $tag has already been published."
    exit 0
  fi
else
  jq -e '.ref == null' <<<"$repo_state" >/dev/null || { echo "Tag $tag already exists without a matching release" >&2; exit 1; }
  notes=$(mktemp)
  trap 'rm -f "$notes"' EXIT
  printf 'V2DPI %s для Windows x64 и macOS 14 и новее.\n' "$version" >"$notes"
  cat >>"$notes" <<'EOF'

**Windows** — скачайте и откройте `V2DPI-windows-x64.msi`, затем запустите V2DPI из меню «Пуск». В версиях 0.1.10 и 0.1.12 также работает кнопка «Обновить». Приложение и сетевой компонент устанавливаются вместе.
**macOS** — выберите DMG для своего Mac (`aarch64` для Apple Silicon или `x86_64` для Intel) и перенесите V2DPI в Applications.

Сборка macOS использует локальную ad-hoc подпись. При первом открытии macOS может потребовать подтверждение в разделе «Конфиденциальность и безопасность».

EOF
  printf '%s\n' "$source_marker" >>"$notes"
  gh release create "$tag" --repo "$repo" --draft --target "$source" --title "V2DPI $version" --notes-file "$notes"
fi

latest=$(jq -r '.latestRelease.tagName // ""' <<<"$repo_state")
promote=true
if [[ $latest =~ ^v([0-9]+\.[0-9]+\.[0-9]+)$ ]]; then
  newest=$(printf '%s\n' "${BASH_REMATCH[1]}" "$version" | sort -V | tail -1)
  [[ $newest == "$version" ]] || promote=false
fi
gh release upload "$tag" "$assets"/* --repo "$repo" --clobber
gh release edit "$tag" --repo "$repo" --draft=false --latest="$promote"
