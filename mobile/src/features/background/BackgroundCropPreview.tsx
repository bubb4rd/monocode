import * as Haptics from "expo-haptics";
import { LinearGradient } from "expo-linear-gradient";
import { useEffect, useMemo, useRef, useState } from "react";
import {
  ActivityIndicator,
  Image,
  Pressable,
  StyleSheet,
  Text,
  useWindowDimensions,
  View,
} from "react-native";
import { Gesture, GestureDetector } from "react-native-gesture-handler";

import { Icon } from "@/ui/Icon";
import { radii, themedStyles, useColors } from "@/ui/theme";

import {
  clampZoom,
  DEFAULT_FRAMING,
  framedImageRect,
  normalizeFraming,
  panFraming,
  zoomFraming,
  type BackgroundFraming,
} from "./framing";
import type { EmptyBackground } from "./useEmptyBackground";

const PREVIEW_HEIGHT = 286;

export function BackgroundCropPreview({
  sourceUri,
  background,
  framingReady,
  opacity,
  framing,
  busy,
  onFramingChange,
  onChoosePhoto,
  onInteractionChange,
}: {
  sourceUri: string | null;
  background: EmptyBackground | null;
  framingReady: boolean;
  opacity: number;
  framing: BackgroundFraming;
  busy: boolean;
  onFramingChange: (next: BackgroundFraming) => void;
  onChoosePhoto: () => void;
  onInteractionChange?: (active: boolean) => void;
}) {
  const colors = useColors();
  const styles = useStyles();
  const window = useWindowDimensions();
  const normalized = normalizeFraming(framing);

  const [imageSize, setImageSize] = useState<{ width: number; height: number } | null>(
    null,
  );
  const [active, setActive] = useState(false);

  const framingRef = useRef(normalized);
  framingRef.current = normalized;
  const onFramingChangeRef = useRef(onFramingChange);
  onFramingChangeRef.current = onFramingChange;
  const onInteractionChangeRef = useRef(onInteractionChange);
  onInteractionChangeRef.current = onInteractionChange;

  const panStartRef = useRef(normalized);
  const pinchStartRef = useRef(normalized);

  useEffect(() => {
    setImageSize(null);
    if (!sourceUri) return;
    let cancelled = false;
    Image.getSize(
      sourceUri,
      (width, height) => {
        if (!cancelled && width > 0 && height > 0) {
          setImageSize({ width, height });
        }
      },
      () => {},
    );
    return () => {
      cancelled = true;
    };
  }, [sourceUri]);

  // Match the phone screen's portrait aspect so the preview crop matches the session 1:1.
  const screenAspect =
    window.height > 0 ? Math.min(0.85, Math.max(0.42, window.width / window.height)) : 0.46;
  const frameHeight = PREVIEW_HEIGHT - 24;
  const frameWidth = Math.round(frameHeight * screenAspect);
  const measuredImage = imageSize ?? { width: frameWidth, height: frameHeight };
  const imageSizeRef = useRef(measuredImage);
  imageSizeRef.current = measuredImage;

  const frameRect = framedImageRect(
    frameWidth,
    frameHeight,
    measuredImage.width,
    measuredImage.height,
    normalized,
  );
  const pannable = frameRect.excessX > 0.5 || frameRect.excessY > 0.5;

  const gesture = useMemo(() => {
    const pan = Gesture.Pan()
      .runOnJS(true)
      .minDistance(2)
      .onBegin(() => {
        panStartRef.current = framingRef.current;
        setActive(true);
        onInteractionChangeRef.current?.(true);
      })
      .onUpdate((event) => {
        const img = imageSizeRef.current;
        const next = panFraming(
          frameWidth,
          frameHeight,
          img.width,
          img.height,
          panStartRef.current,
          event.translationX,
          event.translationY,
        );
        onFramingChangeRef.current(next);
      })
      .onFinalize(() => {
        setActive(false);
        onInteractionChangeRef.current?.(false);
      });

    const pinch = Gesture.Pinch()
      .runOnJS(true)
      .onBegin(() => {
        pinchStartRef.current = framingRef.current;
        setActive(true);
        onInteractionChangeRef.current?.(true);
      })
      .onUpdate((event) => {
        const img = imageSizeRef.current;
        const start = pinchStartRef.current;
        const nextZoom = clampZoom(start.zoom * event.scale);
        const next = zoomFraming(
          frameWidth,
          frameHeight,
          img.width,
          img.height,
          start,
          nextZoom,
          frameWidth / 2,
          frameHeight / 2,
        );
        onFramingChangeRef.current(next);
      })
      .onFinalize(() => {
        setActive(false);
        onInteractionChangeRef.current?.(false);
      });

    const doubleTap = Gesture.Tap()
      .numberOfTaps(2)
      .runOnJS(true)
      .onEnd((_event, success) => {
        if (!success) return;
        void Haptics.selectionAsync();
        onFramingChangeRef.current(DEFAULT_FRAMING);
      });

    return Gesture.Simultaneous(pan, pinch, doubleTap);
  }, [frameWidth, frameHeight]);

  if (!sourceUri) {
    return (
      <Pressable
        accessibilityRole="button"
        accessibilityLabel="Choose photo"
        onPress={onChoosePhoto}
        style={[styles.emptyWell, { backgroundColor: colors.background }]}
      >
        {busy ? (
          <ActivityIndicator color={colors.muted} />
        ) : (
          <View style={styles.previewEmpty}>
            <Icon name="image" size={26} color={colors.muted} />
            <Text style={styles.previewHint}>Choose a photo</Text>
          </View>
        )}
      </Pressable>
    );
  }

  // Show the live positioned photo while interacting or re-baking, and the real
  // dithered+faded render once settled so the preview matches EmptySession accurately.
  const showSettledDither = !active && framingReady && Boolean(background);

  return (
    <GestureDetector gesture={gesture}>
      <View
        accessible
        accessibilityLabel="Background framing preview. Drag to reposition, pinch to zoom, double tap to reset."
        style={[styles.stageWell, { backgroundColor: colors.background }]}
      >
        <View
          style={[
            styles.phoneFrame,
            {
              width: frameWidth,
              height: frameHeight,
              backgroundColor: colors.background,
            },
          ]}
        >
          {showSettledDither && background ? (
            <Image
              source={background.source}
              resizeMode="cover"
              style={[StyleSheet.absoluteFill, { opacity }]}
            />
          ) : (
            <>
              <Image
                source={{ uri: sourceUri }}
                resizeMode="stretch"
                style={{
                  position: "absolute",
                  left: frameRect.left,
                  top: frameRect.top,
                  width: frameRect.width,
                  height: frameRect.height,
                  opacity,
                }}
              />
              <LinearGradient
                pointerEvents="none"
                colors={["transparent", colors.background]}
                locations={[0.16, 0.88]}
                style={StyleSheet.absoluteFill}
              />
            </>
          )}

          {/* Rule-of-thirds guide while actively panning or pinching */}
          {active ? (
            <View pointerEvents="none" style={StyleSheet.absoluteFill}>
              <View style={[styles.gridV, { left: "33.33%" }]} />
              <View style={[styles.gridV, { left: "66.66%" }]} />
              <View style={[styles.gridH, { top: "33.33%" }]} />
              <View style={[styles.gridH, { top: "66.66%" }]} />
            </View>
          ) : null}

          {/* Subtle empty-session silhouette so crop placement is obvious */}
          <View pointerEvents="none" style={styles.silhouette}>
            <View style={styles.silhouetteCenter}>
              <View style={styles.silhouetteMark} />
              <View style={styles.silhouetteLine} />
            </View>
            <View style={styles.silhouetteComposer} />
          </View>

          {busy ? (
            <View pointerEvents="none" style={styles.busyOverlay}>
              <ActivityIndicator color={colors.muted} />
            </View>
          ) : null}
        </View>

        <Text style={styles.hint} pointerEvents="none">
          {pannable ? "Drag or pinch to frame" : "Pinch or zoom to pan"}
        </Text>
      </View>
    </GestureDetector>
  );
}

const useStyles = themedStyles((colors) => ({
  emptyWell: {
    height: 220,
    borderRadius: radii.card - 8,
    overflow: "hidden",
    alignItems: "center",
    justifyContent: "center",
    borderWidth: StyleSheet.hairlineWidth,
    borderColor: colors.stroke,
  },
  stageWell: {
    height: PREVIEW_HEIGHT,
    borderRadius: radii.card - 8,
    overflow: "hidden",
    alignItems: "center",
    justifyContent: "center",
    borderWidth: StyleSheet.hairlineWidth,
    borderColor: colors.stroke,
  },
  phoneFrame: {
    borderRadius: 16,
    borderCurve: "continuous",
    overflow: "hidden",
    borderWidth: 1,
    borderColor: colors.stroke,
  },
  previewEmpty: {
    alignItems: "center",
    gap: 8,
  },
  previewHint: {
    color: colors.muted,
    fontSize: 15,
  },
  gridV: {
    position: "absolute",
    top: 0,
    bottom: 0,
    width: StyleSheet.hairlineWidth,
    backgroundColor: "rgba(255,255,255,0.35)",
  },
  gridH: {
    position: "absolute",
    left: 0,
    right: 0,
    height: StyleSheet.hairlineWidth,
    backgroundColor: "rgba(255,255,255,0.35)",
  },
  silhouette: {
    ...StyleSheet.absoluteFillObject,
    justifyContent: "space-between",
    alignItems: "center",
    paddingTop: 72,
    paddingBottom: 12,
    paddingHorizontal: 10,
  },
  silhouetteCenter: {
    alignItems: "center",
    gap: 6,
  },
  silhouetteMark: {
    width: 24,
    height: 24,
    borderRadius: 12,
    backgroundColor: colors.content,
    opacity: 0.14,
  },
  silhouetteLine: {
    width: 68,
    height: 5,
    borderRadius: 3,
    backgroundColor: colors.content,
    opacity: 0.14,
  },
  silhouetteComposer: {
    width: "100%",
    height: 20,
    borderRadius: 10,
    borderWidth: StyleSheet.hairlineWidth,
    borderColor: colors.stroke,
    backgroundColor: colors.surface,
    opacity: 0.72,
  },
  busyOverlay: {
    ...StyleSheet.absoluteFillObject,
    alignItems: "center",
    justifyContent: "center",
  },
  hint: {
    position: "absolute",
    bottom: 6,
    fontSize: 11,
    color: colors.muted,
  },
}));
