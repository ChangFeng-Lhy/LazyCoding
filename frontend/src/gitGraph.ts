import type { TimelineCommit, TimelineRef } from './gitTypes'

export const SWIMLANE_HEIGHT = 22
export const SWIMLANE_WIDTH = 11
const SWIMLANE_CURVE_RADIUS = 5
const CIRCLE_RADIUS = 4
const CIRCLE_STROKE_WIDTH = 2

export const GRAPH_COLORS = ['#FFB000', '#DC267F', '#994F00', '#40B0A6', '#B66DFF'] as const
const REF_COLOR = '#59A4F9'
const REMOTE_COLOR = '#B180D7'
const TAG_COLOR = '#EA5C00'

export type GraphNode = {
  id: string
  color: string
}

export type ColoredRef = TimelineRef & {
  color: string
}

export type HistoryGraphModel = {
  commit: TimelineCommit
  kind: 'head' | 'node'
  graphParents: string[]
  hiddenParentCount: number
  inputSwimlanes: GraphNode[]
  outputSwimlanes: GraphNode[]
  refs: ColoredRef[]
}

export type BuildHistoryGraphOptions = {
  /** first-parent 模式只画第一父泳道，侧分支父提交用 hiddenParentCount 标记。 */
  firstParent?: boolean
}

export type GraphPath = {
  d: string
  color: string
  strokeWidth: number
  className?: string
}

export type GraphCircle = {
  cx: number
  cy: number
  r: number
  strokeWidth: number
  color?: string
  fill?: string
  kind: 'head-outer' | 'head-inner' | 'merge-outer' | 'merge-inner' | 'node' | 'hidden-parent'
  dashed?: boolean
}

export type RenderedGraph = {
  width: number
  height: number
  paths: GraphPath[]
  circles: GraphCircle[]
}

export type GraphPlaceholder = {
  width: number
  height: number
  paths: GraphPath[]
}

function cloneNodes(nodes: GraphNode[]): GraphNode[] {
  return nodes.map(node => ({ ...node }))
}

function rot(value: number, modulo: number) {
  return ((modulo + (value % modulo)) % modulo)
}

function refExplicitColor(ref: TimelineRef) {
  if (ref.kind === 'head') return REF_COLOR
  if (ref.kind === 'remote') return REMOTE_COLOR
  if (ref.kind === 'tag') return TAG_COLOR
  return undefined
}

function getLabelColor(commit: TimelineCommit) {
  for (const ref of commit.refs) {
    const color = refExplicitColor(ref)
    if (color) return color
  }
  return undefined
}

function compareRefs(left: ColoredRef, right: ColoredRef) {
  const order = (ref: ColoredRef) => {
    if (ref.kind === 'head') return 1
    if (ref.kind === 'remote') return 2
    if (ref.kind === 'tag') return 3
    return 4
  }
  const delta = order(left) - order(right)
  return delta || left.name.localeCompare(right.name)
}

function findLastIndex(nodes: GraphNode[], id: string) {
  for (let index = nodes.length - 1; index >= 0; index -= 1) {
    if (nodes[index]!.id === id) return index
  }
  return -1
}

function circleIndex(model: HistoryGraphModel) {
  const inputIndex = model.inputSwimlanes.findIndex(node => node.id === model.commit.hash)
  return inputIndex !== -1 ? inputIndex : model.inputSwimlanes.length
}

export function graphNodeIndex(model: HistoryGraphModel) {
  return circleIndex(model)
}

export function buildHistoryGraph(
  commits: TimelineCommit[],
  options: BuildHistoryGraphOptions = {},
): HistoryGraphModel[] {
  let colorIndex = -1
  const models: HistoryGraphModel[] = []
  const byHash = new Map(commits.map(commit => [commit.hash, commit]))

  for (const commit of commits) {
    const graphParents = options.firstParent ? commit.parents.slice(0, 1) : commit.parents
    const inputSwimlanes = cloneNodes(models[models.length - 1]?.outputSwimlanes ?? [])
    const outputSwimlanes: GraphNode[] = []
    let firstParentAdded = false

    if (graphParents.length > 0) {
      for (const node of inputSwimlanes) {
        if (node.id === commit.hash) {
          if (!firstParentAdded) {
            outputSwimlanes.push({
              id: graphParents[0]!,
              color: getLabelColor(commit) ?? node.color,
            })
            firstParentAdded = true
          }
          continue
        }
        outputSwimlanes.push({ ...node })
      }
    }

    for (let index = firstParentAdded ? 1 : 0; index < graphParents.length; index += 1) {
      const parent = graphParents[index]!
      let color: string | undefined
      if (index === 0) {
        color = getLabelColor(commit)
      } else {
        color = outputSwimlanes.find(node => node.id === parent)?.color
        if (!color) {
          const parentCommit = byHash.get(parent)
          color = parentCommit ? getLabelColor(parentCommit) : undefined
        }
      }
      if (!color) {
        colorIndex = rot(colorIndex + 1, GRAPH_COLORS.length)
        color = GRAPH_COLORS[colorIndex]!
      }
      outputSwimlanes.push({ id: parent, color })
    }

    const inputIndex = inputSwimlanes.findIndex(node => node.id === commit.hash)
    const nodeIndex = inputIndex !== -1 ? inputIndex : inputSwimlanes.length
    const nodeColor = nodeIndex < outputSwimlanes.length
      ? outputSwimlanes[nodeIndex]!.color
      : nodeIndex < inputSwimlanes.length
        ? inputSwimlanes[nodeIndex]!.color
        : REF_COLOR

    const refs: ColoredRef[] = commit.refs
      .map(ref => ({
        ...ref,
        color: refExplicitColor(ref) ?? nodeColor,
      }))
      .sort(compareRefs)

    models.push({
      commit,
      kind: commit.refs.some(ref => ref.kind === 'head') ? 'head' : 'node',
      graphParents,
      hiddenParentCount: commit.parents.length - graphParents.length,
      inputSwimlanes,
      outputSwimlanes,
      refs,
    })
  }

  return models
}

function path(d: string, color: string, strokeWidth = 1, className?: string): GraphPath {
  return { d, color, strokeWidth, className }
}

function verticalPath(x: number, y1: number, y2: number, color: string, strokeWidth = 1) {
  return path(`M ${x} ${y1} V ${y2}`, color, strokeWidth)
}

function circle(
  index: number,
  radius: number,
  strokeWidth: number,
  kind: GraphCircle['kind'],
  color?: string,
  fill?: string,
): GraphCircle {
  return {
    cx: SWIMLANE_WIDTH * (index + 1),
    cy: SWIMLANE_WIDTH,
    r: radius,
    strokeWidth,
    color,
    fill,
    kind,
  }
}

export function renderHistoryGraph(model: HistoryGraphModel): RenderedGraph {
  const paths: GraphPath[] = []
  const circles: GraphCircle[] = []
  const { commit, inputSwimlanes, outputSwimlanes } = model
  const inputIndex = inputSwimlanes.findIndex(node => node.id === commit.hash)
  const nodeIndex = inputIndex !== -1 ? inputIndex : inputSwimlanes.length
  const nodeColor = nodeIndex < outputSwimlanes.length
    ? outputSwimlanes[nodeIndex]!.color
    : nodeIndex < inputSwimlanes.length
      ? inputSwimlanes[nodeIndex]!.color
      : REF_COLOR

  let outputSwimlaneIndex = 0
  for (let index = 0; index < inputSwimlanes.length; index += 1) {
    const input = inputSwimlanes[index]!
    if (input.id === commit.hash) {
      if (index !== nodeIndex) {
        paths.push(path(
          `M ${SWIMLANE_WIDTH * (index + 1)} 0 A ${SWIMLANE_WIDTH} ${SWIMLANE_WIDTH} 0 0 1 ${SWIMLANE_WIDTH * index} ${SWIMLANE_WIDTH} H ${SWIMLANE_WIDTH * (nodeIndex + 1)}`,
          input.color,
        ))
      } else {
        outputSwimlaneIndex += 1
      }
      continue
    }

    if (outputSwimlaneIndex < outputSwimlanes.length
      && input.id === outputSwimlanes[outputSwimlaneIndex]!.id) {
      if (index === outputSwimlaneIndex) {
        paths.push(verticalPath(SWIMLANE_WIDTH * (index + 1), 0, SWIMLANE_HEIGHT, input.color))
      } else {
        paths.push(path(
          `M ${SWIMLANE_WIDTH * (index + 1)} 0 V 6 A ${SWIMLANE_CURVE_RADIUS} ${SWIMLANE_CURVE_RADIUS} 0 0 1 ${SWIMLANE_WIDTH * (index + 1) - SWIMLANE_CURVE_RADIUS} ${SWIMLANE_HEIGHT / 2} H ${SWIMLANE_WIDTH * (outputSwimlaneIndex + 1) + SWIMLANE_CURVE_RADIUS} A ${SWIMLANE_CURVE_RADIUS} ${SWIMLANE_CURVE_RADIUS} 0 0 0 ${SWIMLANE_WIDTH * (outputSwimlaneIndex + 1)} ${SWIMLANE_HEIGHT / 2 + SWIMLANE_CURVE_RADIUS} V ${SWIMLANE_HEIGHT}`,
          input.color,
        ))
      }
      outputSwimlaneIndex += 1
    }
  }

  for (let index = 1; index < model.graphParents.length; index += 1) {
    const parentOutputIndex = findLastIndex(outputSwimlanes, model.graphParents[index]!)
    if (parentOutputIndex === -1) continue
    const color = outputSwimlanes[parentOutputIndex]!.color
    paths.push(path(
      `M ${SWIMLANE_WIDTH * parentOutputIndex} ${SWIMLANE_HEIGHT / 2} A ${SWIMLANE_WIDTH} ${SWIMLANE_WIDTH} 0 0 1 ${SWIMLANE_WIDTH * (parentOutputIndex + 1)} ${SWIMLANE_HEIGHT} M ${SWIMLANE_WIDTH * parentOutputIndex} ${SWIMLANE_HEIGHT / 2} H ${SWIMLANE_WIDTH * (nodeIndex + 1)}`,
      color,
    ))
  }

  if (inputIndex !== -1) {
    paths.push(verticalPath(SWIMLANE_WIDTH * (nodeIndex + 1), 0, SWIMLANE_HEIGHT / 2, inputSwimlanes[inputIndex]!.color))
  }
  if (model.graphParents.length > 0) {
    paths.push(verticalPath(SWIMLANE_WIDTH * (nodeIndex + 1), SWIMLANE_HEIGHT / 2, SWIMLANE_HEIGHT, nodeColor))
  }

  if (model.kind === 'head') {
    circles.push(circle(nodeIndex, CIRCLE_RADIUS + 3, CIRCLE_STROKE_WIDTH, 'head-outer', nodeColor, nodeColor))
    circles.push(circle(nodeIndex, CIRCLE_RADIUS, CIRCLE_STROKE_WIDTH, 'head-inner', nodeColor))
  } else if (commit.parents.length > 1) {
    circles.push(circle(nodeIndex, CIRCLE_RADIUS + 2, CIRCLE_STROKE_WIDTH, 'merge-outer', nodeColor, nodeColor))
    circles.push(circle(nodeIndex, CIRCLE_RADIUS - 1, CIRCLE_STROKE_WIDTH, 'merge-inner', nodeColor, nodeColor))
  } else {
    circles.push(circle(nodeIndex, CIRCLE_RADIUS + 1, CIRCLE_STROKE_WIDTH, 'node', nodeColor, nodeColor))
  }

  if (model.hiddenParentCount > 0) {
    circles.push({
      cx: SWIMLANE_WIDTH * (nodeIndex + 1) + 8,
      cy: 4,
      r: 2,
      strokeWidth: 1,
      color: nodeColor,
      fill: 'none',
      kind: 'hidden-parent',
      dashed: true,
    })
  }

  return {
    width: SWIMLANE_WIDTH * (Math.max(inputSwimlanes.length, outputSwimlanes.length, 1) + 1),
    height: SWIMLANE_HEIGHT,
    paths,
    circles,
  }
}

export function renderGraphPlaceholder(columns: GraphNode[], highlightIndex?: number): GraphPlaceholder {
  const width = SWIMLANE_WIDTH * (columns.length + 1)
  return {
    width,
    height: SWIMLANE_HEIGHT,
    paths: columns.map((column, index) => verticalPath(
      SWIMLANE_WIDTH * (index + 1),
      0,
      SWIMLANE_HEIGHT,
      column.color,
      index === highlightIndex ? 3 : 1,
    )),
  }
}
