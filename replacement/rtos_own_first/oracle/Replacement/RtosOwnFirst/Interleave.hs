-- | K6 interleaving rows: native cases that run one counted slot's whole call between another exclusive pair's
-- LDREX and STREX on core 0, the place an interrupt landing there would run it.
module Replacement.RtosOwnFirst.Interleave
  ( InterleaveKind (..)
  , InterleaveCase (..)
  , interleaveCases
  , InterleaveResult (..)
  , runInterleave
  ) where

import Control.Monad (forM)
import Data.Bits (shiftL)
import qualified Data.ByteString as B
import Data.Maybe (fromMaybe)
import Data.Word (Word32)
import qualified Emulation.NativeObservation as N
import Emulation.NativeObservation (RegionId (..), RunnerStatus (..))
import Emulation.OwnedCase (CaseId (..), CaseRegion (..), CaseSpec (..), Permission (..), loadObservedBatch, mkRegion, withUncachedAlias, word32le, writeBatch)
import qualified FujiAF.FirstStage as F
import qualified Replacement.RtosOwnFirst.Assembly as A
import Replacement.RtosOwnFirst.Oracle
import Replacement.RtosOwnFirst.Regions (Domain (..), DomainTable)
import System.FilePath ((</>))

data InterleaveKind
  = -- | A task's LDREX on the global lock word, the slot's call, the task's STREX, then one more pair. The CP14
    -- identity the case serves.
    LockPair Word32
  | -- | The slot's counter load as its interrupted wrapper ran it, the slot's call, then the wrapper resumed after
    -- that load.
    CountResume
  deriving (Eq, Show)

data InterleaveCase = InterleaveCase
  { interleaveSlot :: Slot
  , interleaveKind :: InterleaveKind
  , interleaveName :: String
  , interleaveSpec :: CaseSpec
  }

data InterleaveResult = InterleaveResult
  { resultName :: String
  , resultHolds :: Bool
  , resultDetail :: String
  }

lockWord, lockStamp, aliasPage :: Word32
lockWord = 0x400c0804
lockStamp = 0x21
aliasPage = 0x40000000 + counterPageBase

lockRegionId :: RegionId
lockRegionId = RegionId "global-lock"

-- | The counted slots, each with its wrapper symbol and its counter's page offset. The label following the counter
-- load is the wrapper's name with `_resume`.
counted :: [(Slot, String, Word32)]
counted =
  [ (S1618, "xm1_k6_core_index", 0x108)
  , (S148, "xm1_k6_wrap_148", 0x10c)
  , (S16c, "xm1_k6_wrap_16c", 0x110)
  ]

-- | +0x168's argument in these rows: the saved mask with I set.
savedMask :: Word32
savedMask = 0x80

-- | The cases of every counted slot whose wrapper the staged image links: lock pairs on identities 0x4003 and
-- 0x8003, and the resumed count.
interleaveCases :: DomainTable -> Body -> B.ByteString -> Either String [InterleaveCase]
interleaveCases table body symbolBytes =
  either (const (Left "staged symbols are unparsed")) Right (F.parseSymbols symbolBytes) >>= interleaveWith table body

interleaveWith :: DomainTable -> Body -> [F.Symbol] -> Either String [InterleaveCase]
interleaveWith table body symbols = fmap concat . forM [row | row@(_, wrapper, _) <- counted, present wrapper] $ \(slot, wrapper, offset) -> do
  entry <- slotEntry table slot
  resume <- address (wrapper ++ "_resume")
  load <- wordAt (resume - 4)
  let counter = aliasPage + offset
      lockCase identity = build slot ("lock-" ++ slotTag slot ++ "-" ++ N.hexWord32 identity) (Just identity) (lockStub slot entry)
      resumeCase = build slot ("resume-" ++ slotTag slot) Nothing (resumeStub slot entry counter load resume)
  lockPrimary <- lockCase 0x4003
  lockOther <- lockCase 0x8003
  resumed <- resumeCase
  pure
    [ InterleaveCase slot (LockPair 0x4003) (fst lockPrimary) (snd lockPrimary)
    , InterleaveCase slot (LockPair 0x8003) (fst lockOther) (snd lockOther)
    , InterleaveCase slot CountResume (fst resumed) (snd resumed)
    ]
  where
    present name = any ((== name) . F.symbolName) symbols
    address name = case [F.symbolAddress symbol | symbol <- symbols, F.symbolName symbol == name] of
      [value] -> Right value
      _ -> Left ("symbol " ++ name ++ " is missing or repeated")
    wordAt at = case [(fromIntegral (at - base), bytes) | (base, bytes) <- bodyCode body, base <= at, at + 4 <= base + fromIntegral (B.length bytes)] of
      (offset, bytes) : _ -> Right (sum [fromIntegral (B.index bytes (offset + i)) `shiftL` (8 * i) | i <- [0 .. 3]])
      [] -> Left ("no code at " ++ N.hexWord32 at)
    build slot name identity items = do
      stub <- A.assembleAt callerAddress items
      let code = B.concat (map word32le stub)
          base = caseSpec DomainA body name slot (baseRow identity)
      pure
        ( name
        , base
            { caseEntry = N.GuestAddress (fromIntegral callerAddress)
            , -- The lock region's alias holds the tick cell.
              caseRegions = filter (\(CaseRegion region _) -> N.regionIdOf region /= passengerTickId) (caseRegions base)
                ++ [ mkRegion (RegionId "interleave-caller") (N.GuestAddress (fromIntegral callerAddress)) (B.length code) ReadExecute code
                   , withUncachedAlias (mkRegion lockRegionId (N.GuestAddress 0x000c0000) 0x1000 ReadWrite (B.replicate 0x1000 0))
                   ]
            , caseFunctions = caseFunctions base ++ [(N.GuestAddress (fromIntegral callerAddress), fromIntegral (B.length code))]
            }
        )
    baseRow identity = Row (EntryState Supervisor False True 0) 0 1 (TaskAt 0) 0 0 0 bufferPointer identity OrdinaryStack SingleCall
    argument slot = [A.movI A.r0 savedMask | slot == S168]
    lockStub slot entry =
      [A.push [A.lr], A.subI A.sp A.sp 4]
        ++ A.loadAddress A.r2 lockWord ++ [A.ldrex A.r3 A.r2]
        ++ argument slot
        ++ [A.branchLink entry]
        ++ pair 0
        ++ pair 4
        ++ [A.addI A.sp A.sp 4, A.pop [A.pc]]
    pair offset =
      A.loadAddress A.r2 lockWord ++ [A.ldrex A.r3 A.r2 | offset /= 0]
        ++ [A.movI A.r1 lockStamp, A.strex A.r3 A.r1 A.r2]
        ++ A.loadAddress A.r2 traceAddress ++ [A.str A.r3 A.r2 offset]
    -- The resumed `+0x1618` tail returns r0, 0 on core 0; a resumed wrapper branches to its body.
    resumeStub slot entry counter load resume =
      [A.push [A.lr], A.subI A.sp A.sp 12]
        ++ A.loadAddress A.r12 counter
        ++ [A.rawWord load, A.str A.r2 A.sp 0, A.str A.r12 A.sp 4]
        ++ argument slot ++ [A.str A.r0 A.sp 8 | slot == S168]
        ++ [A.branchLink entry, A.ldr A.r2 A.sp 0, A.ldr A.r12 A.sp 4]
        ++ [A.movI A.r0 0 | slot == S1618]
        ++ [A.ldr A.r0 A.sp 8 | slot == S168]
        ++ [A.branchLink resume, A.addI A.sp A.sp 12, A.pop [A.pc]]

-- | Runs every case in one batch under @directory@ and judges it.
runInterleave :: FilePath -> FilePath -> [InterleaveCase] -> IO [InterleaveResult]
runInterleave runner directory cases = do
  _ <- writeBatch directory (map interleaveSpec cases)
  observed <- loadObservedBatch runner (directory </> "batch.json")
  pure [judge one (lookup (CaseId (interleaveName one)) observed) | one <- cases]

judge :: InterleaveCase -> Maybe N.NativeObservation -> InterleaveResult
judge one observed = InterleaveResult (interleaveName one) (null problems) (unwords problems)
  where
    problems = case observed of
      Nothing -> ["not observed"]
      Just observation
        | N.nativeStatus observation /= Returned -> ["status " ++ N.runnerStatusLabel (N.nativeStatus observation)]
        | otherwise -> kindProblems observation
    region observation ident = fromMaybe B.empty (lookup ident (N.nativeMemory observation))
    word bytes offset
      | B.length bytes >= offset + 4 = sum [fromIntegral (B.index bytes (offset + i)) `shiftL` (8 * i) | i <- [0 .. 3]] :: Word32
      | otherwise = 0
    slot = interleaveSlot one
    page observation = region observation counterPageId
    pageWords observation = [(offset, word (page observation) offset) | offset <- [0x108, 0x10c, 0x110]]
    expectedPage factor = [(offset, factor * fromMaybe 0 (lookup offset (counterDeltas slot SingleCall))) | offset <- [0x108, 0x10c, 0x110]]
    expect label actual wanted = [label ++ " " ++ show actual ++ ", expected " ++ show wanted | actual /= wanted]
    kindProblems observation = case interleaveKind one of
      LockPair identity ->
        let trace = region observation (RegionId "call-trace")
            primary = identity == 0x4003
         in expect "first lock STREX status" (word trace 0) (if primary then 1 else 0)
              ++ expect "retried lock STREX status" (word trace 4) 0
              ++ expect "lock word" (word (region observation lockRegionId) 0x804) lockStamp
              ++ expect "counters" (pageWords observation) (expectedPage (if primary then 1 else 0))
      CountResume -> expect "counters" (pageWords observation) (expectedPage 2)
