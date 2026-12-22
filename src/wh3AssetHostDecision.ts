/** What the asset host asks the user during an export, as the main window receives it (`wh3AssetHostDecisionRequest`). */
export type Wh3AssetHostDecisionAction = "continueWithoutSkeleton" | "cancelExport";

export interface Wh3AssetHostDecisionRequest {
  protocolVersion: number;
  requestId: string;
  command: "decisionRequest";
  decisionType: "missingSkeleton";
  skeletonName: string;
  message?: string | null;
}
