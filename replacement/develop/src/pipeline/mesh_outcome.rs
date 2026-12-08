pub(super) struct MeshOrigin { pub x: i32, pub y: i32 }
pub(super) struct MeshPointCount(pub i32);
pub(super) struct MeshTriangleCount(pub i32);

pub(super) enum MeshOutcome {
    InsufficientPoints { retained: MeshPointCount },
    Completed { origin: MeshOrigin, retained_with_corners: MeshPointCount, triangles: MeshTriangleCount },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum MeshField { OriginX, OriginY, Retained, Triangles }

impl MeshOutcome {
    pub(super) fn retained(&self) -> i32 {
        match self {
            Self::InsufficientPoints { retained } => retained.0,
            Self::Completed { retained_with_corners, .. } => retained_with_corners.0,
        }
    }

    /// Publish only fields produced by this result. The earlier acceptance
    /// threshold cannot turn an insufficient result into a completed mesh.
    #[inline]
    pub(super) fn publish(self, threshold: i32, mut write: impl FnMut(MeshField, i32)) -> bool {
        use MeshField::*;
        match self {
            Self::InsufficientPoints { retained } => {
                write(Retained, retained.0);
                write(Triangles, 0);
                false
            }
            Self::Completed { origin, retained_with_corners, triangles } => {
                write(OriginX, origin.x);
                write(OriginY, origin.y);
                write(Retained, retained_with_corners.0);
                write(Triangles, triangles.0);
                threshold <= retained_with_corners.0
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use MeshField::*;

    fn completed(x: i32, y: i32, retained: i32, triangles: i32) -> MeshOutcome {
        MeshOutcome::Completed { origin: MeshOrigin { x, y }, retained_with_corners: MeshPointCount(retained), triangles: MeshTriangleCount(triangles) }
    }

    #[test]
    fn insufficient_result_cannot_be_promoted_by_the_cached_threshold() {
        let mut state = [73, -19, 12, 8];
        let mut fields = Vec::new();
        let mut write = |field, value| {
            fields.push((field, value));
            state[match field { OriginX => 0, OriginY => 1, Retained => 2, Triangles => 3 }] = value;
        };
        let result = MeshOutcome::InsufficientPoints { retained: MeshPointCount(3) };
        assert_eq!(result.retained(), 3);
        assert!(!result.publish(1, &mut write));
        assert!(!MeshOutcome::InsufficientPoints { retained: MeshPointCount(0) }.publish(0, &mut write));
        assert_eq!(state, [73, -19, 0, 0]);
        assert_eq!(fields, [(Retained, 3), (Triangles, 0), (Retained, 0), (Triangles, 0)]);
    }

    #[test]
    fn completed_mesh_publishes_zero_origin_and_exact_counts_even_if_not_accepted() {
        let mut writes = Vec::new();
        let result = completed(0, 0, 4, 2);
        assert_eq!(result.retained(), 4);
        assert!(!result.publish(5, |field, value| writes.push((field, value))));
        assert_eq!(writes, [(OriginX, 0), (OriginY, 0), (Retained, 4), (Triangles, 2)]);
        writes.clear();
        assert!(completed(0, 0, 4, 2).publish(4, |field, value| writes.push((field, value))));
        assert_eq!(writes, [(OriginX, 0), (OriginY, 0), (Retained, 4), (Triangles, 2)]);
    }

    #[test]
    fn completed_threshold_boundary_uses_the_produced_origin() {
        let mut writes = Vec::new();
        assert!(completed(-21, 3, 7, 5).publish(7, |field, value| writes.push((field, value))));
        assert_eq!(writes, [(OriginX, -21), (OriginY, 3), (Retained, 7), (Triangles, 5)]);
    }
}
