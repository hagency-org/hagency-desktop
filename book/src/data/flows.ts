import { coverFlows } from './flows-cover';
import { flowsPart1 } from './flows-part1';
import { flowsPart2 } from './flows-part2';
import { flowsPart3 } from './flows-part3';
import type { FlowViewDef } from './flow-types';

export const chapterFlows: Record<string, FlowViewDef[]> = {
  ...flowsPart1,
  ...flowsPart2,
  ...flowsPart3,
};

export { coverFlows };
export type { FlowViewDef };
