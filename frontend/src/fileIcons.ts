import manifest from 'material-icon-theme/dist/material-icons.json'

type IconDefinition = { iconPath: string }

const iconAssetUrls = import.meta.glob(
  '../node_modules/material-icon-theme/icons/*.svg',
  { eager: true, query: '?url', import: 'default' },
) as Record<string, string>

const assetByFileName = new Map<string, string>()
for (const [path, url] of Object.entries(iconAssetUrls)) {
  assetByFileName.set(path.slice(path.lastIndexOf('/') + 1), url)
}

const iconDefinitions = manifest.iconDefinitions as Record<string, IconDefinition>
const fileNames = manifest.fileNames as Record<string, string>
const fileExtensions = manifest.fileExtensions as Record<string, string>
const folderNames = manifest.folderNames as Record<string, string>
const folderNamesExpanded = manifest.folderNamesExpanded as Record<string, string>

function iconUrl(iconName: string | undefined, fallbackName: string) {
  const definition = iconDefinitions[iconName ?? ''] ?? iconDefinitions[fallbackName]
  const assetName = definition?.iconPath.slice(definition.iconPath.lastIndexOf('/') + 1) ?? 'file.svg'
  return assetByFileName.get(assetName) ?? assetByFileName.get('file.svg') ?? ''
}

function baseName(path: string) {
  return path.slice(path.lastIndexOf('/') + 1)
}

export function fileIconUrl(path: string) {
  const name = baseName(path)
  const matchedName = fileNames[name] ?? fileNames[name.toLowerCase()]
  if (matchedName) return iconUrl(matchedName, manifest.file)

  const parts = name.split('.')
  for (let index = 1; index < parts.length; index += 1) {
    const extension = parts.slice(index).join('.').toLowerCase()
    const matchedExtension = fileExtensions[extension]
    if (matchedExtension) return iconUrl(matchedExtension, manifest.file)
  }

  return iconUrl(manifest.file, manifest.file)
}

export function folderIconUrl(name: string, expanded: boolean) {
  const table = expanded ? folderNamesExpanded : folderNames
  const matched = table[name] ?? table[name.toLowerCase()]
  const fallback = expanded ? manifest.folderExpanded : manifest.folder
  return iconUrl(matched, fallback)
}
