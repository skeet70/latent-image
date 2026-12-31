{-# LANGUAGE OverloadedStrings #-}
-- | witness-off-oracle RUNNER RECORD_1 OFF_PREFIX WORK RESULT
--
-- The switch-off path's linked runs against boot record 1's failure path (`0x1de8`, RECORD_1 the image's first 16 KiB). Both
-- start with every known output on. The owned path must store the known outputs' idle levels, then stock's own stores but for
-- the lamp's pin, and only then touch the pulse timers and the cleaning drive. With nothing armed its fault and tick entries
-- reach their tails with no device store.
module Main (main) where

import Control.Monad (unless)
import Data.Aeson (object, (.=))
import Data.Bits (complement, shiftR, (.&.), (.|.))
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as L
import Data.List (isPrefixOf)
import Data.Maybe (fromMaybe)
import Data.Word (Word32)
import Emulation.NativeObservation
import Emulation.OwnedCase
import FujiAF.JSON (encodeCanonical)
import Numeric (showHex)
import System.Directory (createDirectoryIfMissing)
import System.Environment (getArgs)
import System.Exit (die, exitFailure)
import System.FilePath ((</>))

-- | `Released` is `Tick` with the hold at 0 for 200 ticks. `WatchedTick`, `Leaf`, `Wait` and `Core0Wait` are the hooks of an image whose
-- core 1 has its own witness, at their limits.
data Entry = Stock | Fault | Tick | Panic | Test | Core1 | Released | WatchedTick | Leaf | Wait | LateWait | Core0Wait deriving (Eq, Show)

data Row = Row {rowEntry :: Entry, rowArmed :: [(Word32, Word32)]}

data Images = Images {record1, entries, body, core1, ticks :: B.ByteString}

ga :: Word32 -> GuestAddress
ga = GuestAddress . fromIntegral

le :: [Word32] -> B.ByteString
le = B.concat . map word32le

rows :: [(String, Row)]
rows =
  [ ("fault-unarmed", Row Fault []), ("tick-unarmed", Row Tick []), ("panic-unarmed", Row Panic []), ("core1-unarmed", Row Core1 [])
  , ("fault-shutter", Row Fault [(0, armed 2000)]), ("fault-cleaning", Row Fault [(3, armed 2000)]), ("panic-shutter", Row Panic [(0, armed 2000)])
  , ("tick-before-due", Row Tick [(2, armed 1001)]), ("tick-due", Row Tick [(2, armed 1000)]), ("tick-damaged", Row Tick [(1, 5)])
  , ("core1-shutter", Row Core1 [(0, armed 2000)]), ("test", Row Test [])
  , ("fault-reset", Row Fault [(4, armed 2000)]), ("panic-reset", Row Panic [(4, armed 2000)]), ("core1-reset", Row Core1 [(4, armed 2000)])
  , ("fault-reset-shutter", Row Fault [(0, armed 2000), (4, armed 2000)])
  , ("lens-due", Row Tick [(1, armed 1000)]), ("still-powered", Row Released []), ("released-armed", Row Released [(2, armed 1001)])
  , ("watched-tick-unarmed", Row WatchedTick []), ("watched-tick-due", Row WatchedTick [(2, armed 1000)])
  , ("leaf-unarmed", Row Leaf []), ("leaf-armed", Row Leaf [(0, armed 2000)])
  , ("wait-unarmed", Row Wait []), ("wait-armed", Row Wait [(0, armed 2000)]), ("wait-late", Row LateWait [(0, armed 2000)]), ("wait-core0-armed", Row Core0Wait [(0, armed 2000)]) ]
  where armed tick = 0x80000000 .|. tick

-- | Whether the entry goes on into the switch-off instead of returning.
switches :: Row -> Bool
switches (Row entry words') = case entry of
  Stock -> False
  Test -> True
  Tick -> due
  WatchedTick -> due
  Released -> False
  Core0Wait -> False
  _ -> not (null words')
  where due = any (\(class', word') -> word' < 0x80000000 || class' /= 1 && word' .&. 0x3fffffff <= tickNow) words'

tickNow, returnTo, stateBase :: Word32
tickNow = 1000
returnTo = 0x00981000
stateBase = 0x40b20fc0

-- | Every known output high and on its hardware function, as the worst state before the path.
port :: Word32 -> B.ByteString
port number = le [maybe 0 id (lookup number [(1, 0x6), (2, 0xc800), (3, 0xb0), (7, 0x33)]), 0xffff, 0xffff, 0x5555, 0x5555, 0, if number == 13 then 0x30c55 else 0x55, 0] <> B.replicate 0x20 0

spec :: Images -> String -> Row -> CaseSpec
spec images label row =
  CaseSpec
    { caseId = label
    , caseProvenance = "X-M1 1.50 boot record 1 at 0x1de8 and the linked switch-off path"
    , caseExclusion = "one core; the other core's stop and the supply are not modelled"
    , caseEntry = ga entry
    , caseExit = ga back
    , caseRegions =
        [ if stock then mkRegion (RegionId "record-1") (ga 0) (B.length (record1 images)) ReadExecute (record1 images)
          else mkRegion (RegionId "entries") (ga 0xb28600) 0x200 ReadExecute (B.take 0x1f8 (entries images <> B.replicate 0x200 0) <> le [tail' 0xb287f8, tail' 0xb287fc])
        , mkRegion (RegionId "return") (ga back) 4 ReadExecute (le [0xe12fff1e])
        , mkRegion (RegionId "ports") (ga 0xfff89000) 0x400 ReadWrite (B.concat (map port [0 .. 15]))
        , mkRegion (RegionId "gap") (ga 0x40b20cb4) 8 ReadWrite (le [7, 3])
        , mkRegion (RegionId "hold") (ga 0xfff88084) 4 ReadWrite (le [if rowEntry row == Released then 0 else 1])
        , mkRegion (RegionId "stack") (ga (stackTop - 0x100)) 0x100 ReadWrite (B.replicate 0x100 0)
        ]
          ++ [ region | not stock, region <-
                 [ mkRegion (RegionId "body") (ga 0xb27800) (B.length (body images)) ReadExecute (body images)
                 , mkRegion (RegionId "ticks") (ga 0xb26800) (B.length (ticks images)) ReadExecute (ticks images)
                 , mkRegion (RegionId "log") (ga 0x40b20cc0) 0x200 ReadWrite (B.replicate 0x200 0)
                 , mkRegion (RegionId "motor-commands") (ga 0x016f8648) 8 ReadOnly (le [0, 0])
                 , mkRegion (RegionId "parts-done") (ga 0x015c1e5c) 4 ReadOnly (le [0x1ff])
                 , mkRegion (RegionId "backup-calls") (ga 0x40adc004) 4 ReadOnly (le [4])
                 , mkRegion (RegionId "screen-state") (ga 0x009500ec) 4 ReadOnly (le [if rowEntry row == Released then 0xd else 0])
                 , mkRegion (RegionId "guard-refusal") (ga 0x40b20bfc) 4 ReadOnly (le [0])
                 , mkRegion (RegionId "core1") (ga 0xb35800) (B.length (core1 images)) ReadExecute (core1 images)
                  , mkRegion (RegionId "state") (ga stateBase) 0x40 ReadWrite (le [fromMaybe (if rowEntry row /= Released then 0 else case class' of 8 -> tickNow - 200; 6 -> 0xd0000003; _ -> 0) (lookup class' (rowArmed row)) | class' <- [0 .. 15]])
                 , mkRegion (RegionId "tick-cell") (ga 0x400c0800) 4 ReadOnly (le [tickNow])
                 , withCountingTimer 3750 30000 [] (mkRegion (RegionId "tick-timer") (ga 0xfff91000) 12 ReadOnly (le [0, 30000, 0x23]))
                 , mkRegion (RegionId "timers") (ga 0xfffa9000) 4 ReadWrite (le [0])
                 , mkRegion (RegionId "cleaning") (ga 0xfff10048) 4 ReadWrite (le [0x31])
                 , mkRegion (RegionId "witness") (ga 0x40b20600) 0x100 ReadWrite (le [0x314e5457, 0, 1] <> B.replicate 0xf4 0)
                 , mkRegion (RegionId "shot-state") (ga 0x016f83ac) 4 ReadOnly (le [0])
                 , mkRegion (RegionId "vector-frame") (ga vectorFrame) 0x40 ReadOnly (B.replicate 0x3c 0 <> le [0x00721b10])
                 , mkRegion (RegionId "lamp-stacks") (ga 0xb29c00) 0x400 ReadWrite (B.replicate 0x400 0) ] ]
    , caseFunctions = if stock then [(ga 0x1de8, 0x1e4c - 0x1de8)] else [(ga 0xb27800, fromIntegral (B.length (body images))), (ga 0xb28614, 0x1ec), (ga 0xb26800, fromIntegral (B.length (ticks images))), (ga 0xb35800, 12), (ga 0xb3580c, 28), (ga 0xb35828, fromIntegral (B.length (core1 images)) - 0x28)] ++ [(ga at, 4) | at <- [0xb28600, 0xb28604 .. 0xb28610]]
    , caseInitial = initial
    , caseExpectedStatus = if switches row || rowEntry row == Released && null (rowArmed row) then InstructionBudget else Returned
    , caseExpectedRegisters = [(R4, value) | (R4, value) <- initial]
    , caseExpectedMemory = []
    , caseIgnoredMemory = []
    , caseCp14Identity = Just (if onCore1 row then 0x4004 else 0x4003)
    , caseKernel = Just (KernelCase (InstructionLimit 200000) Nothing Nothing Nothing Nothing [] contexts Nothing (Just (ProvenanceRows 131072)))
    }
  where
    counts = hookCount row
    stock = rowEntry row == Stock
    entry = case rowEntry row of
      Stock -> 0x1de8
      Fault -> 0xb28600
      Tick -> 0xb28604
      Panic -> 0xb28608
      Test -> 0xb2860c
      Core1 -> 0xb28610
      Released -> 0xb28604
      WatchedTick -> 0xb35800
      Leaf -> 0xb3580c
      Wait -> 0xb35828
      LateWait -> 0xb35828
      Core0Wait -> 0xb35828
    back = case rowEntry row of
      Leaf -> 0xb2ac5c
      Wait -> 0xb2a0e4
      LateWait -> 0xb2a0e4
      Core0Wait -> 0xb2a0e4
      _ -> returnTo
    tail' at = 0xea000000 .|. ((returnTo - (at + 8)) `shiftR` 2 .&. 0xffffff)
    contexts = either error id (mapM (uncurry mkStackContext) ([(ga (stackTop - 0x100), ga stackTop)] ++ [(ga low, ga (low + 0x200)) | not stock, low <- [0xb29c00, 0xb29e00]]))
    initial = [(register, 0xa5a50000 + fromIntegral (fromEnum register)) | register <- [R2 .. R12], register `notElem` map fst counts]
      ++ counts ++ [(R0, if rowEntry row == WatchedTick then 0 else argument), (R1, vectorFrame), (Sp, stackTop), (Lr, back), (Cpsr, 0x13)]

-- | The count a hook tests, at its limit.
hookCount :: Row -> [(Register, Word32)]
hookCount row = case rowEntry row of
  Leaf -> [(R2, 5)]
  Wait -> wraps 6
  LateWait -> wraps 40
  Core0Wait -> wraps 6
  _ -> []
  where wraps count = [(R12, count), (R3, count)]

onCore1 :: Row -> Bool
onCore1 row = rowEntry row `elem` [Core1, Leaf, Wait, LateWait]

argument, vectorFrame, stackTop :: Word32
argument = 0x00b2abcc
vectorFrame = 0x00983000
stackTop = 0x00985000

-- | The stores to devices, in order, without the lamp's own.
deviceStores :: NativeObservation -> [(Word32, Word32)]
deviceStores observation =
  [ (fromIntegral at, fromIntegral value)
  | OrderedWrite (Write (GuestAddress at) _) (WriteValue value) <- fromMaybe [] (nativeKernel observation >>= observedOrder)
  , at >= 0xfff00000, not (at == 0xfff893c0 && (value == 0x40000 || value == 0x40004)) ]

lampStores :: NativeObservation -> Int
lampStores observation = length [() | OrderedWrite (Write (GuestAddress 0xfff893c0) _) (WriteValue value) <- fromMaybe [] (nativeKernel observation >>= observedOrder), value `elem` [0x40000, 0x40004]]

-- | Stock's stores with our two differences: the lamp's pin is left alone, and the charger's is driven low.
ourRelease :: [(Word32, Word32)] -> [(Word32, Word32)]
ourRelease stock = map withoutPins ports ++ [(0xfff891c8, 0x00100010), (0xfff891c4, 0x00100010)] ++ hold
  where (ports, hold) = break ((== 0xfff88084) . fst) stock

withoutPins :: (Word32, Word32) -> (Word32, Word32)
withoutPins (at, value)
  | at `elem` [0xfff893c0, 0xfff893c4, 0xfff893c8] = (at, value .&. complement 0x40000)
  | at == 0xfff893cc = (at, value .&. complement 0x300000)
  | at `elem` [0xfff891c0, 0xfff891c4, 0xfff891c8] = (at, value .&. complement 0x100000)
  | at == 0xfff891cc = (at, value .&. complement 0x3000000)
  | otherwise = (at, value)

-- | Stock's lens stop without its level latches.
lensOff :: [(Word32, Word32)]
lensOff =
  [ (0xfff89080, 0x80000000), (0xfff89080, 0x40000000), (0xfff89004, 0x00800000), (0xfff8900c, 0xc0000000), (0xfff89084, 0x10000000), (0xfff89090, 0x03000000)
  , (0xfff89344, 0x01000000), (0xfff89350, 0x00030000), (0xfff89358, 0xc55), (0xfff89344, 0x00040000), (0xfff8934c, 0x00300000), (0xfff89344, 0x00200000), (0xfff8934c, 0x0c000000), (0xfff89358, 0x55) ]

idleStores :: [(Word32, Word32)]
idleStores =
  [ (0xfff89040, 0x00070000), (0xfff8904c, 0x003f0000), (0xfff890c0, 0x00b00000), (0xfff890cc, 0xcf000000), (0xfff891c0, 0x003b0000)
  , (0xfff891cc, 0x0fcf0000), (0xfff89080, 0x80000000), (0xfff89080, 0x40000000), (0xfff89080, 0x08000000) ]

checks :: [(Word32, Word32)] -> Row -> NativeObservation -> [String]
checks stock row subject
  | rowEntry row == Released && null (rowArmed row) =
      ["the outputs are not driven low first " ++ show stores | not (idleStores `isPrefixOf` stores) || any ((/= 0) . (.&. 0xffff) . snd) [store | store@(at, _) <- stores, at .&. 0x3f == 0]]
        ++ ["the lamp does not blink" | lampStores subject < 8] ++ ["the claim" | claim `shiftR` 8 /= 1] ++ ["the cause " ++ showHex cause "" | cause /= 0x1ff60107]
  | not (switches row) =
      ["device stores " ++ show stores | stores /= [store | (1, _) <- rowArmed row, store <- lensOff]]
        ++ ["lamp stores" | lampStores subject /= 0]
        ++ ["the hook's count or a live register" | (register, value) <- hookCount row ++ [(register, value) | not (null (hookCount row)), rowEntry row /= Leaf, (register, value) <- [(R0, argument), (R1, vectorFrame), (R2, 0xa5a50000 + fromIntegral (fromEnum R2)), (Lr, 0xb2a0e4)]], registerValue subject register /= value]
        ++ ["the compare's flags" | not (null (hookCount row)), registerValue subject Cpsr `shiftR` 28 /= 8]
        ++ ["the longest gap or its tick" | rowEntry row == Leaf, fromMaybe B.empty (lookup (RegionId "gap") (nativeMemory subject)) /= le [tickNow, 5]]
        ++ ["r0" | rowEntry row `elem` [Fault, Tick, Released], registerValue subject R0 /= argument]
        ++ ["r1" | rowEntry row == Fault, registerValue subject R1 /= vectorFrame]
        ++ ["sp" | registerValue subject Sp /= stackTop] ++ ["the interrupt mask" | registerValue subject Cpsr .&. 0xff /= 0x13]
  | map fst (rowArmed row) == [4] =
      ["the outputs are not set idle twice and the lens stopped " ++ show stores | stores /= idleStores ++ idleStores ++ lensOff]
        ++ ["the lamp does not blink" | lampStores subject < 8] ++ ["the claim is not core " ++ show core | claim `shiftR` 8 /= core + 1]
        ++ ["the frame's hold" | hold /= 1]
  | otherwise =
      ["the outputs, the ports or the hold differ from stock's: " ++ difference | not (wanted `isPrefixOf` stores)]
        ++ ["the timers do not follow the hold" | take 1 (drop (length wanted) stores) /= [(0xfffa9000, 0x0fff0000)]]
        ++ ["the cleaning drive" | any ((== 0xfff10048) . fst) stores /= (3 `elem` map fst (rowArmed row))]
        ++ ["the lamp does not blink" | lampStores subject < 8]
        ++ ["the claim is not core " ++ show core | claim `shiftR` 8 /= core + 1]
  where
    stores = deviceStores subject
    difference = case [(at, want, got) | (at, want, got) <- zip3 [0 :: Int ..] (map Just wanted) (map Just stores ++ repeat Nothing), want /= got] of
      (at, want, got) : _ -> "store " ++ show at ++ " " ++ hex want ++ " is " ++ hex got
      [] -> "none"
    hex = maybe "missing" (\(at, value) -> showHex at (' ' : showHex value ""))
    wanted = idleStores ++ ourRelease stock
    core = if onCore1 row then 1 else 0
    cause = readWordAt (fromMaybe B.empty (lookup (RegionId "state") (nativeMemory subject))) 0x1c
    claim = readWordAt (fromMaybe B.empty (lookup (RegionId "state") (nativeMemory subject))) 0x14
    hold = readWordAt (fromMaybe B.empty (lookup (RegionId "state") (nativeMemory subject))) 0x18

main :: IO ()
main = do
  args <- getArgs
  (runner, record, prefix, work, result) <- case args of
    [r, b, p, w, o] -> pure (r, b, p, w, o)
    _ -> die "usage: witness-off-oracle RUNNER RECORD_1 OFF_PREFIX WORK RESULT"
  images <- Images <$> B.readFile record <*> B.readFile (prefix ++ "-entries.bin") <*> B.readFile (prefix ++ "-body.bin") <*> B.readFile (prefix ++ "-core1.bin") <*> B.readFile (prefix ++ "-ticks.bin")
  createDirectoryIfMissing True work
  stockBatch <- writeBatch (work </> "stock") [spec images "stock" (Row Stock [])]
  ownedBatch <- writeBatch (work </> "owned") [spec images name row | (name, row) <- rows]
  stock <- concatMap (deviceStores . snd) <$> loadObservedBatch runner stockBatch
  unless (length stock == 16 * 6 + 1) (die ("stock's failure path made " ++ show (length stock) ++ " device stores"))
  owned <- map snd <$> loadObservedBatch runner ownedBatch
  let verdicts = [(name, checks stock row subject, subject) | ((name, row), subject) <- zip rows owned]
      failed = [name | (name, _ : _, _) <- verdicts]
  mapM_ (\(name, failures, _) -> putStrLn (name ++ ": " ++ if null failures then "holds" else show failures)) verdicts
  createDirectoryIfMissing True result
  L.writeFile (result </> "results.json") (L.fromStrict (encodeCanonical (object
    ["holds" .= null failed, "rows" .= [object ["row" .= name, "failures" .= failures, "instructions" .= show (instructionCount (nativeInstructions subject))] | (name, failures, subject) <- verdicts]])))
  unless (null failed) exitFailure
