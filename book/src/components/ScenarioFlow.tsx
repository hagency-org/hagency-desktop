import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  ReactFlow,
  Background,
  MiniMap,
  Handle,
  Position,
  MarkerType,
  applyNodeChanges,
  type Node,
  type NodeProps,
  type Edge,
  type NodeChange,
  type EdgeChange,
  type ReactFlowInstance,
} from '@xyflow/react';
import { b, t, url, type Locale } from '@/data/book';
import type { FlowNodeDef, FlowViewDef, HandleSide } from '@/data/flow-types';

type FlowMapNode = Node<{ def: FlowNodeDef; lang: Locale }, 'scenario'>;
type Selection = { kind: 'node'; id: string } | { kind: 'edge'; id: string };

const SIDES: Record<HandleSide, Position> = {
  top: Position.Top,
  right: Position.Right,
  bottom: Position.Bottom,
  left: Position.Left,
};

const uiCopy = {
  step: b('Step / Node', '定位节点'),
  prev: b('Prev', '上一步'),
  next: b('Next', '下一步'),
  fit: b('Fit', '适配'),
  reset: b('Reset', '重置'),
  zoomIn: b('Zoom in', '放大'),
  zoomOut: b('Zoom out', '缩小'),
  help: b(
    'Click any node or arrow to inspect actions, UI path & tips. Drag canvas to pan; use + / − or Fit to zoom.',
    '点击任意节点或连线查看具体操作、界面入口与注意事项；拖动画布可平移，右上角按钮可缩放或重置视图。',
  ),
  nodeLabel: b('SELECTED STEP', '当前节点'),
  edgeLabel: b('TRANSITION', '流转关系'),
  entryLabel: b('UI Entry / Path', '界面入口 / 路径'),
  checksLabel: b('Key points', '操作要点'),
  commandLabel: b('Command / Prompt', '命令 / 指令模板'),
  copy: b('Copy', '复制'),
  copied: b('Copied', '已复制'),
  openFlow: b('Open scenario flowchart', '进入该场景流程图'),
};

function ScenarioNode({ data, selected }: NodeProps<FlowMapNode>) {
  const { def, lang } = data;
  return (
    <div className={`flow-component flow-${def.color}${selected ? ' is-selected' : ''}`}>
      {(Object.entries(SIDES) as [HandleSide, Position][]).flatMap(([side, pos]) => [
        <Handle key={`in-${side}`} id={`in-${side}`} type="target" position={pos} isConnectable={false} />,
        <Handle key={`out-${side}`} id={`out-${side}`} type="source" position={pos} isConnectable={false} />,
      ])}
      <div className="flow-component-head">
        <span className="flow-component-layer">
          <i />
          {t(def.badge, lang)}
        </span>
        {def.linkSlug && <span className="flow-node-jump" aria-hidden="true">↗</span>}
      </div>
      <strong>{t(def.title, lang)}</strong>
      <span className="flow-component-interface">{t(def.hint, lang)}</span>
    </div>
  );
}

const nodeTypes = { scenario: ScenarioNode };

function buildNodes(view: FlowViewDef, lang: Locale): FlowMapNode[] {
  return view.nodes.map(def => ({
    id: def.id,
    type: 'scenario',
    position: { x: def.x, y: def.y },
    data: { def, lang },
    width: 236,
    ariaLabel: t(def.title, lang),
    deletable: false,
  }));
}

interface Props {
  lang: Locale;
  views: FlowViewDef[];
  flowId: string;
}

export default function ScenarioFlow({ lang, views, flowId }: Props) {
  const [viewId, setViewId] = useState<string>(views[0].id);
  const view = views.find(v => v.id === viewId) ?? views[0];
  const [nodes, setNodes] = useState<FlowMapNode[]>(() => buildNodes(view, lang));
  const [selection, setSelection] = useState<Selection>({ kind: 'node', id: view.initial });
  const [theme, setTheme] = useState<'dark' | 'light'>('dark');
  const [copied, setCopied] = useState(false);
  const instance = useRef<ReactFlowInstance<FlowMapNode, Edge> | null>(null);

  useEffect(() => {
    const update = () =>
      setTheme(document.documentElement.dataset.theme === 'light' ? 'light' : 'dark');
    update();
    const observer = new MutationObserver(update);
    observer.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ['data-theme'],
    });
    return () => observer.disconnect();
  }, []);

  const changeView = (id: string) => {
    const target = views.find(v => v.id === id) ?? views[0];
    setViewId(target.id);
    setNodes(buildNodes(target, lang));
    setSelection({ kind: 'node', id: target.initial });
    setCopied(false);
    requestAnimationFrame(() => {
      instance.current?.fitView({ padding: 0.16, duration: 220 });
    });
  };

  const onNodesChange = useCallback((changes: NodeChange<FlowMapNode>[]) => {
    setNodes(prev => applyNodeChanges(changes, prev));
    const sel = changes.find(c => c.type === 'select' && c.selected);
    if (sel && 'id' in sel) {
      setSelection({ kind: 'node', id: sel.id });
      setCopied(false);
    }
  }, []);

  const onEdgesChange = useCallback((changes: EdgeChange[]) => {
    const sel = changes.find(c => c.type === 'select' && c.selected);
    if (sel && 'id' in sel) {
      setSelection({ kind: 'edge', id: sel.id });
      setCopied(false);
    }
  }, []);

  const nodeIds = view.nodes.map(n => n.id);
  const currentNodeIdx =
    selection.kind === 'node' ? nodeIds.indexOf(selection.id) : -1;

  const stepBy = (delta: number) => {
    const base = currentNodeIdx === -1 ? 0 : currentNodeIdx;
    const nextIdx = (base + delta + nodeIds.length) % nodeIds.length;
    const nextId = nodeIds[nextIdx];
    setSelection({ kind: 'node', id: nextId });
    setCopied(false);
  };

  const edges = useMemo<Edge[]>(() => {
    return view.edges.map((item, idx) => {
      const from = nodes.find(n => n.id === item.from);
      const to = nodes.find(n => n.id === item.to);
      if (!from || !to) {
        return { id: item.id, source: item.from, target: item.to };
      }

      const dx = to.position.x - from.position.x;
      const dy = to.position.y - from.position.y;
      const horiz = Math.abs(dx) >= Math.abs(dy);

      const defaultSource: HandleSide = horiz
        ? dx >= 0
          ? 'right'
          : 'left'
        : dy >= 0
          ? 'bottom'
          : 'top';
      const defaultTarget: HandleSide = horiz
        ? dx >= 0
          ? 'left'
          : 'right'
        : dy >= 0
          ? 'top'
          : 'bottom';

      const sourceSide = item.sourceSide ?? defaultSource;
      const targetSide = item.targetSide ?? defaultTarget;

      const active =
        selection.kind === 'edge'
          ? selection.id === item.id
          : selection.id === item.from || selection.id === item.to;

      const strokeColor = active
        ? item.dashed
          ? 'var(--amber)'
          : 'var(--teal)'
        : 'var(--flow-edge)';

      return {
        id: item.id,
        source: item.from,
        target: item.to,
        type: 'smoothstep',
        pathOptions: { offset: 22, borderRadius: 10 },
        sourceHandle: `out-${sourceSide}`,
        targetHandle: `in-${targetSide}`,
        label: item.label ? t(item.label, lang) : undefined,
        deletable: false,
        animated: active && !item.dashed,
        selected: selection.kind === 'edge' && selection.id === item.id,
        markerEnd: {
          type: MarkerType.ArrowClosed,
          color: strokeColor,
          width: 17,
          height: 17,
        },
        ...(item.bidirectional
          ? {
              markerStart: {
                type: MarkerType.ArrowClosed,
                color: strokeColor,
                width: 17,
                height: 17,
              },
            }
          : {}),
        style: {
          stroke: strokeColor,
          strokeWidth: active ? 2.1 : 1.3,
          strokeDasharray: item.dashed ? '5 4' : undefined,
        },
        labelStyle: {
          fill: active ? strokeColor : 'var(--muted)',
          fontSize: 11,
          fontWeight: 500,
          fontFamily: 'var(--font)',
        },
        labelBgStyle: {
          fill: 'var(--bg-2)',
          fillOpacity: 0.96,
        },
        labelBgPadding: [7, 4],
        labelBgBorderRadius: 4,
        zIndex: active ? 10 : idx,
      };
    });
  }, [view, nodes, lang, selection]);

  const selectedNode =
    selection.kind === 'node' ? view.nodes.find(n => n.id === selection.id) : undefined;
  const selectedEdge =
    selection.kind === 'edge' ? view.edges.find(e => e.id === selection.id) : undefined;
  const edgeFrom = selectedEdge ? view.nodes.find(n => n.id === selectedEdge.from) : undefined;
  const edgeTo = selectedEdge ? view.nodes.find(n => n.id === selectedEdge.to) : undefined;

  const copyCommand = async (cmd: string) => {
    try {
      await navigator.clipboard.writeText(cmd);
      setCopied(true);
      setTimeout(() => setCopied(false), 1600);
    } catch {
      // ignore
    }
  };

  const canvasHeight = view.height ?? 540;

  return (
    <div
      className="flow-explorer"
      data-scenario-flow={flowId}
      data-view={viewId}
      data-color-mode={theme}
    >
      {views.length > 1 && (
        <div
          className="flow-view-switch"
          role="group"
          aria-label={t(b('Flowchart views', '切换流程视图'), lang)}
        >
          {views.map(v => (
            <button
              key={v.id}
              type="button"
              data-flow-view={v.id}
              aria-pressed={viewId === v.id}
              onClick={() => changeView(v.id)}
            >
              {t(v.title, lang)}
            </button>
          ))}
        </div>
      )}

      <div className="flow-toolbar">
        <div className="flow-toolbar-left">
          <p className="flow-view-sub">{t(view.subtitle, lang)}</p>
        </div>

        <div className="flow-toolbar-right">
          <label htmlFor={`select-${flowId}`} className="sr-only">
            {t(uiCopy.step, lang)}
          </label>
          <select
            id={`select-${flowId}`}
            value={selection.kind === 'node' ? selection.id : ''}
            onChange={e => {
              setSelection({ kind: 'node', id: e.target.value });
              setCopied(false);
            }}
          >
            {view.nodes.map((n, i) => (
              <option key={n.id} value={n.id}>
                {String(i + 1).padStart(2, '0')} · {t(n.title, lang)}
              </option>
            ))}
          </select>

          <div className="flow-map-controls">
            <button type="button" onClick={() => stepBy(-1)}>
              ← {t(uiCopy.prev, lang)}
            </button>
            <button type="button" onClick={() => stepBy(1)}>
              {t(uiCopy.next, lang)} →
            </button>
            <button
              type="button"
              data-flow-zoom="in"
              aria-label={t(uiCopy.zoomIn, lang)}
              onClick={() => instance.current?.zoomIn({ duration: 150 })}
            >
              +
            </button>
            <button
              type="button"
              data-flow-zoom="out"
              aria-label={t(uiCopy.zoomOut, lang)}
              onClick={() => instance.current?.zoomOut({ duration: 150 })}
            >
              −
            </button>
            <button
              type="button"
              onClick={() => instance.current?.fitView({ padding: 0.16, duration: 180 })}
            >
              {t(uiCopy.fit, lang)}
            </button>
            <button
              type="button"
              onClick={() => {
                setNodes(buildNodes(view, lang));
                setSelection({ kind: 'node', id: view.initial });
                setCopied(false);
                requestAnimationFrame(() =>
                  instance.current?.fitView({ padding: 0.16, duration: 180 }),
                );
              }}
            >
              {t(uiCopy.reset, lang)}
            </button>
          </div>
        </div>
      </div>

      <div
        className="flow-canvas"
        style={{ height: `${canvasHeight}px` }}
        role="region"
        aria-label={t(view.title, lang)}
      >
        <ReactFlow<FlowMapNode, Edge>
          key={viewId}
          nodes={nodes.map(n => ({
            ...n,
            selected: selection.kind === 'node' && selection.id === n.id,
          }))}
          edges={edges}
          nodeTypes={nodeTypes}
          onNodesChange={onNodesChange}
          onEdgesChange={onEdgesChange}
          onInit={inst => {
            instance.current = inst;
          }}
          onNodeClick={(_, node) => {
            setSelection({ kind: 'node', id: node.id });
            setCopied(false);
          }}
          onNodeDoubleClick={(_, node) => {
            if (node.data.def.linkSlug) {
              window.location.href = url(lang, node.data.def.linkSlug);
            }
          }}
          onEdgeClick={(_, edge) => {
            setSelection({ kind: 'edge', id: edge.id });
            setCopied(false);
          }}
          nodesConnectable={false}
          edgesReconnectable={false}
          deleteKeyCode={null}
          multiSelectionKeyCode={null}
          selectionKeyCode={null}
          fitView
          fitViewOptions={{ padding: 0.16 }}
          minZoom={0.25}
          maxZoom={2.0}
          zoomOnScroll={false}
          preventScrolling={false}
          colorMode={theme}
        >
          <Background color="var(--line)" gap={22} size={1} />
          <MiniMap
            position="bottom-left"
            style={{ width: 112, height: 72 }}
            pannable
            zoomable
            nodeColor="var(--flow-edge)"
            maskColor="var(--flow-minimap-mask)"
          />
        </ReactFlow>
      </div>

      <p className="flow-help">{t(uiCopy.help, lang)}</p>

      <div className="flow-inspector" data-flow-inspector aria-live="polite">
        <div className="flow-inspector-main">
          <span className="eyebrow">
            {selectedNode ? t(selectedNode.badge, lang) : t(uiCopy.edgeLabel, lang)}
          </span>
          <h3>
            {selectedNode
              ? t(selectedNode.title, lang)
              : edgeFrom && edgeTo
                ? `${t(edgeFrom.title, lang)} → ${t(edgeTo.title, lang)}`
                : ''}
          </h3>
          <p>
            {selectedNode
              ? t(selectedNode.summary, lang)
              : selectedEdge?.detail
                ? t(selectedEdge.detail, lang)
                : selectedEdge?.label
                  ? t(selectedEdge.label, lang)
                  : ''}
          </p>

          {selectedNode?.linkSlug && (
            <div className="flow-inspector-cta">
              <a className="button button-small" href={url(lang, selectedNode.linkSlug)}>
                {t(uiCopy.openFlow, lang)} →
              </a>
            </div>
          )}
        </div>

        <div className="flow-inspector-meta">
          {selectedNode?.entry && (
            <div className="inspector-block">
              <h4>{t(uiCopy.entryLabel, lang)}</h4>
              <code className="inspector-entry">{t(selectedNode.entry, lang)}</code>
            </div>
          )}

          {selectedNode?.bullets && selectedNode.bullets.length > 0 && (
            <div className="inspector-block">
              <h4>{t(uiCopy.checksLabel, lang)}</h4>
              <ul>
                {selectedNode.bullets.map((item, i) => (
                  <li key={i}>{t(item, lang)}</li>
                ))}
              </ul>
            </div>
          )}

          {selectedNode?.command && (
            <div className="inspector-block">
              <div className="inspector-cmd-head">
                <h4>{t(uiCopy.commandLabel, lang)}</h4>
                <button
                  type="button"
                  className="copy-button"
                  onClick={() => copyCommand(selectedNode.command!)}
                >
                  {copied ? t(uiCopy.copied, lang) : t(uiCopy.copy, lang)}
                </button>
              </div>
              <pre className="inspector-cmd">
                <code>{selectedNode.command}</code>
              </pre>
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
