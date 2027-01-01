import { Box3, type Vector3 } from "three";

/** Keeps the previews of the two sides of "Visualize by mod" on one camera, framing and playback. */
export type PreviewSyncSide = "vanilla" | "modded";

export type PreviewSyncCamera = { position: Vector3; target: Vector3 };

export type PreviewSyncAnimation = { path: string; fragmentPath?: string; metadataPath?: string };

export type PreviewSyncPlayback = {
  isPlaying?: boolean;
  speed?: number;
  /** An empty path means no animation. */
  animation?: PreviewSyncAnimation;
  /** A seek; not remembered. */
  time?: number;
};

export type PreviewSyncMember = {
  /** The bounds of the loaded model; absent while nothing is loaded. */
  box: () => Box3 | undefined;
  frame: (box: Box3) => void;
  applyCamera: (camera: PreviewSyncCamera) => void;
  applyPlayback: (playback: PreviewSyncPlayback) => void;
};

export const createPreviewSync = () => {
  const members = new Map<PreviewSyncSide, PreviewSyncMember>();
  const boxes = new Map<PreviewSyncSide, Box3>();
  const playback: PreviewSyncPlayback = {};
  let camera: PreviewSyncCamera | undefined;
  // Set while a member is being moved: its controls report the move as a change of their own.
  let applying = false;

  const apply = (action: () => void) => {
    const was = applying;
    applying = true;
    try {
      action();
    } finally {
      applying = was;
    }
  };

  /** Frames every side (or `only`) on the bounds of all of them, so both have the same scale. */
  const frame = (only?: PreviewSyncSide) => {
    const union = new Box3();
    for (const box of boxes.values()) union.union(box);
    if (union.isEmpty()) return;
    apply(() => {
      for (const [side, member] of members) {
        if (only && side !== only) continue;
        member.frame(union);
        if (camera) member.applyCamera(camera);
      }
    });
  };

  const others = (side: PreviewSyncSide) =>
    [...members].filter(([other]) => other !== side).map(([, member]) => member);

  return {
    join(side: PreviewSyncSide, member: PreviewSyncMember) {
      members.set(side, member);
      const box = member.box();
      if (box) boxes.set(side, box);
      return () => {
        if (members.get(side) !== member) return;
        members.delete(side);
        boxes.delete(side);
      };
    },
    /** A side finished loading a model. */
    loaded(side: PreviewSyncSide, box: Box3) {
      boxes.set(side, box);
      // Once the user has moved the camera only the new side is framed, so the view stays.
      frame(camera ? side : undefined);
      members.get(side)?.applyPlayback(playback);
      for (const member of members.values()) member.applyPlayback({ time: 0 });
    },
    unloaded(side: PreviewSyncSide) {
      boxes.delete(side);
    },
    publishCamera(side: PreviewSyncSide, next: PreviewSyncCamera) {
      if (applying) return;
      camera = { position: next.position.clone(), target: next.target.clone() };
      apply(() => {
        for (const member of others(side)) member.applyCamera(camera!);
      });
    },
    publishPlayback(side: PreviewSyncSide, change: PreviewSyncPlayback) {
      const { time: _time, ...kept } = change;
      Object.assign(playback, kept);
      for (const member of others(side)) member.applyPlayback(change);
    },
  };
};

export type PreviewSync = ReturnType<typeof createPreviewSync>;
