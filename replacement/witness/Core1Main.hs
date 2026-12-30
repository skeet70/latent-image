{-# LANGUAGE OverloadedStrings #-}
-- | witness-core1-oracle RUNNER LOADER_B KD3A_FFBOOT KD3B_FFBOOT WORK RESULT
--
-- Core 1's bounded waits and tick leaf as staged: domain B's vector at its two back-edges and its lock acquire, stock's in
-- KD3a and K9's in KD3b, against stock loader B with the word free. The tick timer steps at each read; the other core's
-- release and core 0's tick are its stores at declared wraps.
module Main (main) where

import Control.Monad (unless)
import Data.Aeson (object, (.=))
import Data.Bits (shiftL, shiftR, (.&.), (.|.))
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as L
import Data.Char (toLower)
import qualified Data.Map.Strict as M
import Data.Maybe (fromMaybe)
import Data.Word (Word32)
import Emulation.NativeObservation
import Emulation.OwnedCase
import FujiAF.JSON (encodeCanonical)
import Replacement.Witness.Decode (waitFields)
import System.Directory (createDirectoryIfMissing)
import System.Environment (getArgs)
import System.Exit (die, exitFailure)
import System.FilePath ((</>))

data Site = Vector | VectorClaim | Acquire | OwnedAcquire | Tick deriving (Eq, Show, Enum, Bounded)

data Release = Kept | FreedAt Int deriving (Eq, Show)

data Core = Core0 | Core1 deriving (Eq, Show)

data Row = Row {rowSite :: Site, rowCore :: Core, rowHeld :: Word32, rowRelease :: Release, rowTicksAt :: [Int], rowOwner :: Word32, rowRunning :: Word32}

data Images = Images {stockB, familiesImage, schedulerImage :: B.ByteString}

data Role = Stock | Staged deriving (Eq, Show)

globalLock, lockB, waiter, lockRecord, stackTop, tcmTop, workerTask, standbyTask, core0Block :: Word32
globalLock = 0x400c0804
lockB = 0x400e4580
waiter = 0x00981000
lockRecord = 0x00980000
stackTop = 0x00985000
tcmTop = 0x70002000
workerTask = 0x400efecc + 87 * 56
standbyTask = 0x400f12ec
core0Block = 0x40b20600

readsPerWrap, timerReload, timerStep :: Int
readsPerWrap = 8
timerReload = 30000
timerStep = timerReload `div` readsPerWrap

lockOf :: Site -> Word32
lockOf site = if site `elem` [Acquire, OwnedAcquire] then lockB else globalLock

acquires :: Site -> Bool
acquires site = lockOf site == lockB

taken :: Row -> Word32
taken row = case rowSite row of
  Acquire -> 1
  OwnedAcquire -> waiter
  _ -> 0x12

ga :: Word32 -> GuestAddress
ga = GuestAddress . fromIntegral

le :: [Word32] -> B.ByteString
le = B.concat . map word32le

page :: Int -> [(Word32, Word32)] -> B.ByteString
page size = foldl (\bytes (offset, value) -> B.take (fromIntegral offset) bytes <> word32le value <> B.drop (fromIntegral offset + 4) bytes) (B.replicate size 0)

-- | Whether the wait ends in the case's budget.
ends :: Row -> Bool
ends row = rowHeld row == 0 || rowRelease row /= Kept || rowSite row == Tick

spec :: Images -> Role -> String -> Row -> CaseSpec
spec images role label row =
  CaseSpec
    { caseId = map toLower label
    , caseProvenance = "X-M1 1.50 loader B and the staged KD3 images"
    , caseExclusion = "one wait on one core; the other core is the timer's declared stores"
    , caseEntry = ga entry
    , caseExit = ga waiter
    , caseRegions =
        [ code "loader-b" 0xd0000 0xdaa0
        , mkRegion (RegionId "waiter") (ga waiter) 4 ReadExecute (le [0xe12fff1e])
        -- A tick callback's sp is not a multiple of 8, which a case's is: `add sp, sp, #4; b 0xd0b58`.
        , mkRegion (RegionId "tick-entry") (ga 0x982000) 8 ReadExecute (le [0xe28dd004, 0xea000000 .|. ((0xd0b58 - 0x98200c) `shiftR` 2 .&. 0xffffff)])
        , withCountingTimer timerStep timerReload stores (mkRegion (RegionId "tick-timer") (ga 0xfff91000) 12 ReadOnly (le [0, fromIntegral timerReload, 0x23]))
        , mkRegion (RegionId "global-lock") (ga 0x400c0800) 0x10 ReadWrite (le [7, if site == Tick then 0x12 else if acquires site then 0 else held, 0, 0])
        , mkRegion (RegionId "locks-b") (ga lockB) 8 ReadWrite (le [if acquires site then held else 0, 0])
        , mkRegion (RegionId "active-b") (ga 0x400e44c0) 0x80 ReadOnly (page 0x80 [(0x0c, 32)])
        , mkRegion (RegionId "nesting-b") (ga 0x400e4564) 4 ReadOnly (le [1])
        , mkRegion (RegionId "running-b") (ga 0x400e4720) 4 ReadOnly (le [rowRunning row])
        , mkRegion (RegionId "record-a") (ga 0x4004f118) 0x44 ReadOnly (page 0x44 [(0, 2), (0x40, 0xb20a10)])
        , mkRegion (RegionId "record-b") (ga 0x400df0d8) 0x44 ReadOnly (page 0x44 [])
        , mkRegion (RegionId "gate-mask") (ga 0x409570ac) 4 ReadOnly (le [0x3f])
        , mkRegion (RegionId "machines") (ga 0x40972e8c) 8 ReadOnly (le [0, 0])
        , mkRegion (RegionId "task-1") (ga (0x4005ff0c + 0x0c)) 4 ReadOnly (le [1])
        , mkRegion (RegionId "guard") (ga 0x40b20bf8) 8 ReadOnly (le [0, 0])
        , mkRegion (RegionId "witness") (ga core0Block) 0x200 ReadWrite (page 0x200 [(0, 0x314e5457), (0x08, 1), (0x18, 1), (0x34, rowOwner row), (0x134, 1)])
        , mkRegion (RegionId "lamp") (ga 0xfff893c0) 4 ReadWrite (le [0])
        , mkRegion (RegionId "lock-record") (ga lockRecord) 4 ReadOnly (le [lockB])
        , mkRegion (RegionId "stack") (ga (stackTop - 0x200)) 0x200 ReadWrite (page 0x200 [(0x1d0 + 0x1c, 0x69cbf4)])
        , mkRegion (RegionId "tcm") (ga (tcmTop - 0x200)) 0x200 ReadWrite (page 0x200 [(0x1f4, 0xa5a5000b), (0x1f8, waiter), (0x1fc, stackTop - 0x30)])
        ]
          ++ (if role == Stock then [] else
            [code "loader-a" 0x40000 0xdae0, code "bank" 0xb2a000 0xc000, mkRegion (RegionId "bank-stack") (ga 0xb29e00) 0x200 ReadWrite (B.replicate 0x200 0)])
    , caseFunctions = [(ga start, end - start) | (start, end) <- functions]
    , caseInitial = initial
    , caseExpectedStatus = if ends row then (if returns then Returned else StopAddress) else InstructionBudget
    , caseExpectedRegisters = [(R4, value) | (R4, value) <- initial]
    , caseExpectedMemory = []
    , caseIgnoredMemory = []
    , caseCp14Identity = Just (if rowCore row == Core0 then 0x4003 else 0x4004)
    , caseKernel = Just (KernelCase (InstructionLimit 400000) (if returns then Nothing else Just (ga 0xd02c0)) Nothing Nothing Nothing [] contexts Nothing (Just (ProvenanceRows 131072)))
    }
  where
    site = rowSite row
    returns = acquires site || site == Tick
    image = if site == OwnedAcquire then schedulerImage images else familiesImage images
    bytesAt at size = if role == Stock then stockB images else B.take size (B.drop (fromIntegral at) image)
    code name at size = mkRegion (RegionId name) (ga at) size ReadExecute (bytesAt at size)
    held = if role == Stock then 0 else rowHeld row
    entry = case site of
      Vector -> 0xd0258
      VectorClaim -> 0xd02a0
      Tick -> 0x982000
      _ -> 0xd398c
    stores = [TimerStore wrap (ga 0x400c0800) (7 + index) | (index, wrap) <- zip [1 ..] (rowTicksAt row)]
      ++ [TimerStore wrap (ga (lockOf site)) 0 | FreedAt wrap <- [rowRelease row], rowHeld row /= 0]
    functions =
      [(0xd0258, 0xd02a0), (0xd02a0, 0xd0368), (0xd0b58, 0xd0b5c), (0x982000, 0x982008), (0xd27b8, 0xd27d4), (0xd27d4, 0xd27fc), (0xd2828, 0xd2830), (0xd398c, 0xd39c8)]
        ++ [span' | role == Staged, span' <- [(0x4b500, 0x4b518), (0xb2a000, 0xb2bc00)]]
    contexts = either error id (mapM (uncurry mkStackContext) ([(ga (stackTop - 0x200), ga stackTop), (ga (tcmTop - 0x200), ga tcmTop)] ++ [(ga 0xb29e00, ga 0xb2a000) | role == Staged]))
    initial = [(register, M.findWithDefault (0xa5a50000 + fromIntegral (fromEnum register)) register arguments) | register <- [R0 .. R12]]
      ++ [(Sp, if site == Tick then tcmTop - 0x10 else stackTop), (Lr, waiter), (Cpsr, 0xd3)]
    arguments = M.fromList ([(R0, lockRecord) | acquires site] ++ [(R0, 1) | site == Tick])

data Lamp = Untouched | Sent deriving (Eq, Show)

-- | The row's lamp, and whether its wait expired. A wait on core 0 never does.
wanted :: Row -> (Lamp, Bool)
wanted row
  | rowHeld row == 0 || rowCore row == Core0 || early = (Untouched, False)
  | rowOwner row /= 0 || rowRunning row == standbyTask || live = (Untouched, True)
  | otherwise = (Sent, True)
  where
    early = case rowRelease row of { FreedAt wrap -> wrap < 200; Kept -> False }
    -- Each interval of 200 wraps after an expiry looks again.
    live = case rowTicksAt row of
      [] -> False
      moves -> and [any (\move -> move > from && move <= from + 200) moves | from <- [0, 200 .. lastExpiry - 200]]
    lastExpiry = case rowRelease row of { FreedAt wrap -> wrap `div` 200 * 200; Kept -> maximum (200 : map (\move -> (move + 199) `div` 200 * 200) (rowTicksAt row)) }

rows :: [(String, Row)]
rows =
  [ (show site ++ "-" ++ name, Row site core held release ticks owner running)
  | site <- [Vector, VectorClaim, Acquire, OwnedAcquire]
  , let holder = case site of { Acquire -> 0xb210d0; OwnedAcquire -> 0xb2c300; _ -> 0x11 }
  , (name, core, held, release, ticks, owner, running) <-
      [ ("free", Core1, 0, Kept, [], 0, workerTask)
      , ("freed-3", Core1, holder, FreedAt 3, [], 0, workerTask)
      , ("freed-199", Core1, holder, FreedAt 199, [], 0, workerTask)
      , ("freed-230", Core1, holder, FreedAt 230, [], 0, workerTask)
      , ("kept", Core1, holder, Kept, [], 0, workerTask)
      , ("tick-moves-freed-230", Core1, holder, FreedAt 230, [100], 0, workerTask)
      , ("tick-stops-after-one-interval", Core1, holder, FreedAt 430, [100], 0, workerTask)
      , ("tick-moves-in-both-intervals", Core1, holder, FreedAt 430, [100, 300], 0, workerTask)
      , ("tick-moves-while-sending", Core1, holder, FreedAt 330, [250], 0, workerTask)
      , ("lamp-owned", Core1, holder, FreedAt 230, [], 2, workerTask)
      , ("standby", Core1, holder, FreedAt 230, [], 0, standbyTask)
      ] ++ [("core-0-freed-230", Core0, holder, FreedAt 230, [], 0, workerTask) | acquires site]
  ] ++ [("Tick", Row Tick Core1 0 Kept [] 0 workerTask)]

region :: String -> NativeObservation -> B.ByteString
region name observation = fromMaybe B.empty (lookup (RegionId name) (nativeMemory observation))

checks :: Row -> CaseSpec -> NativeObservation -> NativeObservation -> [String]
checks row staged stock subject =
  ["ends " ++ show (caseOutcome staged subject) | not outcome]
    ++ (if ends row then
          ["register " ++ show register | register <- [R4 .. R11] ++ [Sp], registerValue stock register /= registerValue subject register]
          ++ ["cpsr control bits" | registerValue stock Cpsr .&. 0x1ff /= registerValue subject Cpsr .&. 0x1ff]
          ++ ["r0" | rowSite row /= Tick, registerValue stock R0 /= registerValue subject R0]
          ++ ["lock word " ++ hexWord32 lockWord | rowSite row /= Tick, lockWord /= taken row]
        else ["lock word " ++ hexWord32 lockWord | lockWord /= rowHeld row])
    ++ (case lamp of
      Untouched -> ["lamp stores" | not (null lamps)] ++ ["a frame was written" | any (/= 0) frame]
      Sent -> ["the lamp was not driven" | length lamps < 8]
        ++ ["the lamp was not restored" | ends row, last lamps /= 0x40000]
        ++ [name ++ " is not " ++ value | (name, value) <- wantedFrame, (name, value) `notElem` waitFields (take (if acquires (rowSite row) then 6 else 4) frame)])
    ++ ["the owner word" | ends row, core0Word 0x34 /= rowOwner row]
    ++ ["longest wait " ++ hexWord32 (core1Word waitAt) | core1Word waitAt /= longest]
    ++ ["the wait mark" | (core1Word 0x3c, core1Word 0x40) /= if expired && acquires (rowSite row) then (lockB, waiter) else (0, 0)]
    ++ (if rowSite row /= Tick then [] else ["the tick's words " ++ show ticked | ticked /= [7, 0, 0x69cbf4, 1, 0, 0]])
  where
    (lamp, expired) = wanted row
    outcome = case caseOutcome staged subject of
      OutcomeReturned -> ends row
      OutcomeStopped _ -> ends row
      OutcomeNoReturnWithin _ _ -> not (ends row)
      _ -> False
    lockWord = if acquires (rowSite row) then readWordAt (region "locks-b" subject) 0 else readWordAt (region "global-lock" subject) 4
    core0Word offset = readWordAt (region "witness" subject) offset
    core1Word offset = core0Word (0x100 + offset)
    waitAt = if acquires (rowSite row) then 0x48 else 0x44
    longest = case rowRelease row of
      _ | expired -> 0xff000000 .|. rowHeld row
      FreedAt wrap | rowCore row == Core1 -> fromIntegral wrap `shiftL` 24 .|. rowHeld row
      -- Core 0's count starts again at each interval.
      FreedAt wrap -> fromIntegral (max (wrap `mod` 200) 0) `shiftL` 24 .|. rowHeld row
      Kept -> 0
    frame = [core1Word (0x5c + 4 * index) | index <- [0 .. 5]]
    ticked = [core1Word 0x14, core1Word 0x18, core1Word 0x58, core1Word 0x38, core1Word 0x4c, core1Word 0x50]
    lamps = [fromIntegral value :: Word32 | OrderedWrite (Write (GuestAddress 0xfff893c0) _) (WriteValue value) <- fromMaybe [] (nativeKernel subject >>= observedOrder)]
    wantedFrame = [("running_b", "88"), ("core_0_exception", "2"), ("core_0_pc", "0xb20a10")]
      ++ if acquires (rowSite row) then [("site", "core 1's lock acquire"), ("lock_word", hex' (rowHeld row)), ("waiter", "0x981000")] else [("site", "core 1's IRQ vector"), ("tag", "0x11")]
    hex' value = "0x" ++ dropWhile (== '0') (drop 2 (hexWord32 value))

main :: IO ()
main = do
  args <- getArgs
  (runner, paths, work, result) <- case args of
    [r, b, k, s, w, o] -> pure (r, [b, k, s], w, o)
    _ -> die "usage: witness-core1-oracle RUNNER LOADER_B KD3A_FFBOOT KD3B_FFBOOT WORK RESULT"
  bytes <- mapM B.readFile paths
  images <- case bytes of
    [b, k, s] -> pure (Images b k s)
    _ -> die "unreachable inputs"
  createDirectoryIfMissing True work
  let stockRow row = row {rowHeld = 0, rowTicksAt = []}
  stockRuns <- writeBatch (work </> "stock") [spec images Stock (name ++ "-stock") (stockRow row) | (name, row) <- rows] >>= loadObservedBatch runner
  stagedRuns <- writeBatch (work </> "staged") [spec images Staged name row | (name, row) <- rows] >>= loadObservedBatch runner
  let verdicts = [(name, checks row (spec images Staged name row) stock subject) | ((name, row), (_, stock), (_, subject)) <- zip3 rows stockRuns stagedRuns]
      failed = [name | (name, _ : _) <- verdicts]
  mapM_ (\(name, failures) -> putStrLn (name ++ ": " ++ show failures)) [v | v@(_, _ : _) <- verdicts]
  putStrLn (show (length verdicts) ++ " rows, " ++ show (length failed) ++ " failures")
  L.writeFile result (L.fromStrict (encodeCanonical (object ["holds" .= null failed, "rows" .= [object ["row" .= name, "failures" .= failures] | (name, failures) <- verdicts]])))
  unless (null failed) exitFailure
