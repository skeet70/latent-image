-- | The stack of a task whose body a unit of ours holds, bounded over the final image, and stock's words that unit relies on.
module Replacement.RootTask.TaskStack
  ( TaskStack (..)
  , Held (..)
  , faceSearchStack
  , depth
  , refusals
  ) where

import qualified A32
import Data.Bits ((.&.))
import qualified Data.ByteString as B
import qualified Data.Map.Strict as M
import qualified Data.Set as S
import Data.Word (Word32)
import Numeric (showHex)
import Replacement.RootTask.AddressNames (addressPairs)
import Replacement.RootTask.NandGuards (wordAt)
import qualified StockStack as Walk

-- | A word of the image and what depends on it.
data Held = Held {heldAt, heldWord :: Word32, heldBecause :: String} deriving (Eq, Show)

data TaskStack = TaskStack
  { stackEntry :: Word32
  , stackCode :: (Word32, Word32)
  , stackBytes :: Word32
  , stackServices :: [(Word32, Word32)]  -- ^ stock's and the kernel's entries the code calls, and the bytes each needs
  , stackCompletions :: [(Word32, Word32)]  -- ^ what the task's own body calls through a register
  , stackLimits :: [(Word32, Word32)]  -- ^ our entries that a completion calls, and the bytes its figure has for them
  , stackHeld :: [Held]
  } deriving (Eq, Show)

-- | Task 55. The figures are `emulation/s2-bounds/NestWalk.hs`'s over `3c0f28c5316d1bb6`, 2026-12-31.
faceSearchStack :: TaskStack
faceSearchStack = TaskStack
  { stackEntry = 0x106ceec
  , stackCode = (0x1064850, 0x10713e4)
  , stackBytes = 0xc00
  , stackServices =
      [ (0x42634, 32), (0x6499d0, 64), (0x649c4c, 72), (0x649ddc, 64), (0x64e918, 296), (0x64eb20, 104), (0x69b328, 100), (0x69b7a4, 72)
      , (0x69f8fc, 4), (0x6a3a6c, 4), (0x6aa838, 768), (0x7235d8, 40), (0x7236b0, 32), (0x723cb8, 40), (0x723ce8, 288), (0x723ffc, 36)
      , (0x72503c, 304), (0x725318, 312), (0x7257a8, 24), (0x73aca4, 688) ]
  , stackCompletions = [(0xe747a8, 1912), (0xeede5c, 1788)]
  , stackLimits = [(0x106638c, 672)]
  , stackHeld =
      [ Held 0x10662a4 0xe3a05037 "task 55 has another number"
      , Held 0x10662c8 0xe3a00b03 "task 55's stack is not 3,072 bytes"
      , Held 0x10662d0 0xe3a00007 "task 55's priority is not 7"
      , Held 0xef8d04 0xe3a00005 (closes 43), Held 0xfe906c 0xe3a03005 (closes 47), Held 0x103953c 0xe3a03005 (closes 48) ] }
  where closes task = "task " ++ show (task :: Int) ++ "'s priority is not 5, so it can close or start the face search inside a list of tasks 43, 47 and 48"

-- | An interrupt's first entry on the task's stack, and the room to keep.
interruptEntry, room :: Word32
interruptEntry = 88
room = 256

-- | The deepest path from the entry.
depth :: TaskStack -> B.ByteString -> Either String Word32
depth task image = bound (stackEntry task) >>= \deepest -> deepest <$ mapM_ limited (stackLimits task)
  where
    limited (entry, most) = bound entry >>= \needs ->
      if needs <= most then Right () else Left (hex entry ++ " needs " ++ show needs ++ " bytes, a completion counts " ++ show most)
    bound entry = case Walk.stockDepth (Walk.stockCode [(0, image)] []) supplied indirect Walk.noSwitches entry of
      Left refusal -> Left (hex entry ++ ": " ++ show refusal)
      Right report -> let Walk.StackDepth bytes = Walk.reportDepth report in Right bytes
    supplied = Walk.Supplied (M.fromList [(entry, Walk.StackDepth bytes) | (entry, bytes) <- stackServices task ++ stackCompletions task])
    indirect = Walk.IndirectTargets
      { Walk.rootTable = 0, Walk.rootSlots = M.empty, Walk.contextLocks = [], Walk.loadedWords = const Nothing
      -- A panic's svc ends the path.
      , Walk.supervisorEntries = [Walk.SupervisorEntry (Walk.CodeRange 0 maxBound) 0 0 0], Walk.excludeFatalReports = True
      , Walk.callbackSites = M.fromList
          [ (at, Walk.CallbackSite (if inBody at then map fst (stackCompletions task) else closures) Walk.DeclaredTargetsClosed)
          | at <- code, A32.BranchExchange _ True _ <- [A32.decode at (wordAt image at)] ] }
    (from, to) = stackCode task
    code = [from, from + 4 .. to - 4]
    -- The functions the code passes on as addresses.
    closures = S.toList (S.fromList [named | at <- code, named <- take 1 (addressPairs image from at (wordAt image at)), named >= from, named < to, saves (wordAt image named)])
    -- The body ends where the next function saves its registers.
    inBody at = maybe False (\start -> at >= start && at < bodyEnd start) (A32.directTarget (stackEntry task) (wordAt image (stackEntry task)))
    bodyEnd start = case [at | at <- [start + 4, start + 8 .. to - 4], saves (wordAt image at)] of
      end : _ -> end
      [] -> to
    saves word = word .&. 0xffffc000 == 0xe92d4000

-- | Why the image may not run the unit.
refusals :: TaskStack -> B.ByteString -> [String]
refusals task image =
  [ heldBecause held ++ ": " ++ hex (heldAt held) ++ " holds " ++ hex (wordAt image (heldAt held)) | held <- stackHeld task, wordAt image (heldAt held) /= heldWord held ]
  ++ case depth task image of
    Left problem -> [problem]
    Right deepest | deepest + interruptEntry + room <= stackBytes task -> []
                  | otherwise -> ["the task's stack: " ++ show deepest ++ " and " ++ show interruptEntry ++ " bytes of " ++ show (stackBytes task) ++ " leave less than " ++ show room]

hex :: Word32 -> String
hex value = "0x" ++ showHex value ""
