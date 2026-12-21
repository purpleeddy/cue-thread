// The tag is display-only. Download links always resolve through GitHub's latest redirect.
export async function latestTag(request = fetch) {
  try {
    const response = await request('https://api.github.com/repos/purpleeddy/cue-thread/releases/latest', {
      credentials: 'omit',
      referrerPolicy: 'no-referrer',
      cache: 'no-cache',
      signal: AbortSignal.timeout(5000),
    })
    if (!response.ok) return ''
    const { tag_name, draft, prerelease } = await response.json()
    return !draft && !prerelease && typeof tag_name === 'string' && /^v\d+\.\d+\.\d+$/.test(tag_name)
      ? tag_name
      : ''
  } catch {
    return ''
  }
}

export function bilingualAvailable(tag) {
  const version = /^v(\d+)\.(\d+)\.(\d+)$/.exec(tag)
  if (!version) return false
  const [, major, minor, patch] = version.map(Number)
  return major > 0 || minor > 1 || (minor === 1 && patch >= 2)
}
