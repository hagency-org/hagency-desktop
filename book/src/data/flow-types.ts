import type { Text } from './book';

export type NodeColor = 'teal' | 'blue' | 'amber' | 'muted';
export type HandleSide = 'top' | 'right' | 'bottom' | 'left';

export interface FlowNodeDef {
  id: string;
  x: number;
  y: number;
  color: NodeColor;
  badge: Text;
  title: Text;
  hint: Text;
  summary: Text;
  entry?: Text;
  bullets?: Text[];
  command?: string;
  linkSlug?: string;
}

export interface FlowEdgeDef {
  id: string;
  from: string;
  to: string;
  label?: Text;
  detail?: Text;
  dashed?: boolean;
  bidirectional?: boolean;
  sourceSide?: HandleSide;
  targetSide?: HandleSide;
}

export interface FlowViewDef {
  id: string;
  title: Text;
  subtitle: Text;
  initial: string;
  height?: number;
  nodes: FlowNodeDef[];
  edges: FlowEdgeDef[];
}
