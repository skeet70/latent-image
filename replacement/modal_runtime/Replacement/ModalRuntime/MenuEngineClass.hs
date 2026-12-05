{-# LANGUAGE GHC2021 #-}

-- | The event class of a stage event at `0xd4dd2c`, derived from the menu tables, the event's
-- registers and the block at entry. The owned engine (`replacement/menu_engine/src/engine.rs`)
-- runs every kind of `0xbfa234`, its default arm included; an event halts the unit only when the
-- block names a record outside the tables, no node is open, or kind 1 names an empty or
-- out-of-range registry slot.
module Replacement.ModalRuntime.MenuEngineClass
  ( StageEvent (..)
  , MenuBlock (..)
  , menuBlock
  , MenuTree
  , menuTree
  , Direction (..)
  , GroupKind (..)
  , FrameKind (..)
  , OwnedClass (..)
  , Halting (..)
  , EventClass (..)
  , deriveClass
  , isOwned
  ) where

import qualified Data.ByteString as B
import Data.Bits (shiftL, (.|.))
import qualified Data.Map.Strict as M
import Data.Word (Word32)
import Replacement.ModalRuntime.MenuEngineTree (Address (..), RegistryEntry (..), TableNode (..), TablesDocument (..))

-- | The four words `0xd4dd2c` receives in r0-r3: kind, node, id, extra.
data StageEvent = StageEvent {stageKind :: Word32, stageNode :: Word32, stageId :: Word32, stageExtra :: Word32}
  deriving (Eq, Show)

-- | The block words the class reads: the open node record (`0x009571d0`), the cursor
-- (`0x009571d8`), the total rows (`0x009571e8`), the cursor-stack entries' cursors
-- (`0x00957554 + 0x10 * i`) and the stack depth (`0x009575f4`).
data MenuBlock = MenuBlock
  { blockOpenRecord :: Maybe Address
  , blockCursor :: Word32
  , blockTotal :: Word32
  , blockStackCursors :: [Word32]
  , blockDepth :: Word32
  }
  deriving (Eq, Show)

blockBytes :: Int
blockBytes = 0x430

stackFrames :: Int
stackFrames = 10

-- | The block from its 0x430 little-endian bytes at `0x009571d0`.
menuBlock :: B.ByteString -> Either String MenuBlock
menuBlock bytes
  | B.length bytes /= blockBytes = Left "a menu block is 0x430 bytes"
  | otherwise = Right MenuBlock
      { blockOpenRecord = if record == 0 then Nothing else Just (Address record)
      , blockCursor = word 8
      , blockTotal = word 0x18
      , blockStackCursors = [word (0x384 + 0x10 * frame) | frame <- [0 .. stackFrames - 1]]
      , blockDepth = word 0x424
      }
 where
  record = word 0
  word offset = foldr (\index acc -> (acc `shiftL` 8) .|. fromIntegral (B.index bytes (offset + index))) 0 [0 .. 3]

-- | The menu tables by record address, with the registry `0x0081babc` by slot.
data MenuTree = MenuTree {treeNodes :: M.Map Address TableNode, treeRegistry :: M.Map Word32 Address}

menuTree :: TablesDocument -> MenuTree
menuTree document = MenuTree
  (M.fromList [(nodeAddress node, node) | node <- documentNodes document])
  (M.fromList [(registrySlot entry, at) | entry <- documentRegistry document, Just at <- [registryAddress entry]])

data Direction = Down | Up deriving (Eq, Show)

-- | Kinds `0x45`..`0x48`: `0xbf9c1c`'s arms.
data GroupKind
  = -- | `0x45`: back within a group of four.
    GroupBack
  | -- | `0x46`: forward within a group of four.
    GroupForward
  | -- | `0x47`: up to the fourth row not hidden.
    GroupStepUp
  | -- | `0x48`: down to the fourth row not hidden.
    GroupStepDown
  deriving (Eq, Show)

-- | Kinds 6..`0xb`.
data FrameKind = PopMoveDownPush | PopMoveUpPush | PushMoveDownPop | PushMoveUpPop | SeekPushMoveDownPop | SeekPushMoveUpPop
  deriving (Eq, Show)

data OwnedClass
  = RowMove Direction
  | -- | Kinds 4 and 5 whose id is the open node's rows per page, with a nonzero node word.
    PageMove Direction
  | -- | Kinds 4 and 5 with id 0, which `0xbf9f44` returns 0 for.
    ZeroStep
  | GroupMove GroupKind
  | -- | Kind `0xe`, with the seek of ids `0x17` and `0x18` first.
    Push
  | Pop
  | Open
  | Close
  | FrameMove FrameKind
  | -- | Kinds `0x10`..`0x12`.
    MultiLevel Word32
  | Reopen
  | -- | A kind `0xbfa234` sends to its default arm, which returns 0.
    DefaultArm Word32
  deriving (Eq, Show)

-- | Why the engine halts on an event.
data Halting
  = NoOpenNode
  | UnknownRecord Address
  | RegistrySlot
  deriving (Eq, Show)

data EventClass = OwnedEvent OwnedClass | HaltEvent Halting deriving (Eq, Show)

isOwned :: EventClass -> Bool
isOwned (OwnedEvent _) = True
isOwned (HaltEvent _) = False

registrySlots :: Word32
registrySlots = 0x86

deriveClass :: MenuTree -> MenuBlock -> StageEvent -> EventClass
deriveClass tree block event = either HaltEvent OwnedEvent $ do
  current <- case blockOpenRecord block of
    Nothing -> Right Nothing
    Just at -> maybe (Left (UnknownRecord at)) (Right . Just) (M.lookup at (treeNodes tree))
  case stageKind event of
    1
      | stageNode event < registrySlots, M.member (stageNode event) (treeRegistry tree) -> Right Open
      | otherwise -> Left RegistrySlot
    kind -> do
      open <- maybe (Left NoOpenNode) Right current
      Right $ case kind of
        2 -> Close
        4 -> rowMove open Down
        5 -> rowMove open Up
        6 -> FrameMove PopMoveDownPush
        7 -> FrameMove PopMoveUpPush
        8 -> FrameMove PushMoveDownPop
        9 -> FrameMove PushMoveUpPop
        0xa -> FrameMove SeekPushMoveDownPop
        0xb -> FrameMove SeekPushMoveUpPop
        0xe -> Push
        0xf -> Pop
        0x13 -> Reopen
        0x45 -> GroupMove GroupBack
        0x46 -> GroupMove GroupForward
        0x47 -> GroupMove GroupStepUp
        0x48 -> GroupMove GroupStepDown
        _ | kind `elem` [0x10, 0x11, 0x12] -> MultiLevel kind
        _ -> DefaultArm kind
 where
  rowMove open direction
    | nodeRowsPerPage open == stageId event && stageNode event /= 0 = PageMove direction
    | stageId event == 0 = ZeroStep
    | otherwise = RowMove direction
