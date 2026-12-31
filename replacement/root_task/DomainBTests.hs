-- | `domainBChanges` on a synthetic image: what each step writes, and the parents and links it refuses.
module Main (main) where

import Control.Monad (unless)
import Data.Bits (shiftR)
import qualified Data.ByteString as B
import Data.Either (isLeft)
import Data.List (find, sort, sortOn)
import Data.Word (Word32)
import Emulation.Sha256 (sha256, sha256Hex)
import Replacement.RootTask.DomainB
import Replacement.RootTask.NandGuards (Change (..), Guard (..), backupGuard, jump, nandGuards, wordAt)
import Replacement.RootTask.RootImage (core1Leaving, core1Stub)
import Replacement.RootTask.WitnessPlacement (coreGateWords, trapFill)
import System.Exit (exitFailure)

le :: Word32 -> B.ByteString
le word = B.pack [fromIntegral (word `shiftR` place) | place <- [0, 8, 16, 24]]

put :: B.ByteString -> (Word32, B.ByteString) -> B.ByteString
put image (at, bytes) = B.concat [B.take (fromIntegral at) image, bytes, B.drop (fromIntegral at + B.length bytes) image]

known :: Either String a -> a
known = either error id

stock :: B.ByteString
stock = B.replicate 0xdaa0 0x5a

parent :: B.ByteString
parent = foldl' put (B.replicate 0x1040000 0) (
  [(guardEntry g, le (known (jump (guardEntry g) (guardRefuser g)))) | g <- backupGuard : nandGuards]
    ++ [ (0xaefb80, le 0xaf0e40), (0xaef7ac, le (known (jump 0xaef7ac 0xaf0f20))), (0xd0000, stock), (0xd3550, B.replicate 0xb4 0x11)
       , (0xd0cf4, le 0xeafffffe), (0xd0b58, le (known (jump 0xd0b58 0x4b500))), (0x4b500, B.concat (replicate 0x213 (le trapFill)))
       , (0x4b448, B.concat (map le (known (coreGateWords 0x4b448 0xb2501c)))), (0x4b514, le (known (jump 0x4b514 0xb28500))), (0x40b58, le (known (jump 0x40b58 0xb25000))) ])

-- | A body of three words for each unit with a range, and a word of loader B for each unit.
unitLink :: Unit -> Linked
-- Two words over stock and one over the fill at the end of `Queues`' run.
unitLink InterruptControl = Linked [(0xd6000, B.replicate 8 0x44), (fillAt, B.replicate 4 0x45)] [0xd6000] [0xd6000]
unitLink unit = Linked (body ++ witness ++ [(entry, B.replicate 8 0x33 <> (if unit == Queues then le trapFill else B.empty)) | unit /= Core1Witness]) [entry] [entry]
  where
    entry = 0xd5000 + 0x20 * fromIntegral (fromEnum unit)
    body = [(low, B.replicate 12 (fromIntegral (fromEnum unit + 1))) | Just (low, _) <- [bodyRange unit]]
    witness = [(0xb2a0e0, le 0xe35c00c8) | unit == Core1Witness] ++ [(at, le 0xea000000) | unit == Core1Witness, at <- [0x4b514, 0xd0288, 0xd029c, 0xd02bc, 0xd0cf4, 0xd39b0]] ++ [(at, le (known (jump at to))) | unit == Core1Witness, (at, to) <- [(0x4b478, 0xb2a00c), (0x40b58, 0xb2a040)]]

fillAt :: Word32
fillAt = 0xd5008 + 0x20 * fromIntegral (fromEnum Queues)

links :: Step -> [(Unit, Linked)]
links step = [(unit, unitLink unit) | unit <- concatMap unitsOf [minBound .. step]]

apply :: B.ByteString -> Changes -> B.ByteString
apply image made = foldl' put image [(changeAddress c, le (changeNew c)) | c <- changesMade made]

main :: IO ()
main = do
  let families = known (domainBChanges Families [] stock parent (links Families))
      after = apply parent families
      scheduler = known (domainBChanges Scheduler [] stock after (links Scheduler))
      final = apply after scheduler
      interrupts = known (domainBChanges Interrupts [] stock final (links Interrupts))
      controlled = apply final interrupts
      refused name step image = (name, isLeft (domainBChanges step [] stock image (links step)))
      other unit run = [(u, if u == unit then link {linkedRuns = run : linkedRuns link} else link) | (u, link) <- links Families]
      refusedLink name with = (name, isLeft (domainBChanges Families [] stock parent with))
      -- The hooks and two words of code, as the safety stage's report gives them.
      safetyWords = [(0xb25028, 0xeb000d74), (0xb2806c, 0xea000187), (0xb2a0e0, 0xeafff9a6), (0xb28600, 0xe3a00001), (0xb28604, 0xe12fff1e)]
      safe = foldl' put final [(at, le word) | (at, word) <- safetyWords]
      safety = safetyRuns ([((at, at + 4), sha256Hex (sha256 (le word))) | (at, word) <- safetyWords] ++ [((0xaca400, 0xaca420), "")])
      refusedSafety name runs image = (name, isLeft (domainBChanges Interrupts runs stock image (links Interrupts)))
      stub = B.concat (map le (known (core1Leaving 0x4b500)))
      rooted = foldl' put parent [(core1Stub, stub), (0xd0b58, le (known (jump 0xd0b58 core1Stub)))]
      fillerWords image = [at | at <- [0xb2a000, 0xb2a004 .. 0xb35ffc], wordAt image at == filler]
      stray at to = strayReferences (put after (at, le to)) (links Families) (replacedRuns families)
      -- movw r0, #0x5024; movt r0, #0xd, then the code that uses r0.
      strayPair use = strayReferences (put after (0x620000, B.concat (map le ([0xe3050024, 0xe340000d] ++ use)))) (links Families) (replacedRuns families)
      checks =
        [ ("every bank word is a body or filler after KD3a", length (fillerWords after) == (0xc000 - 9 * 12 - 4) `div` 4)
        , ("KD3b replaces filler with its two bodies", length (fillerWords final) == length (fillerWords after) - 6)
        , ("each change states the word it replaces", and [wordAt parent (changeAddress c) == changeOld c | c <- changesMade families])
        , ("KD3a arms core 1's step", wordAt after 0xb20734 == 1)
        , ("the tick hook stays ROOT1's when its stub leads to the step gate", fmap (find ((== 0xd0b58) . changeAddress) . changesMade) (domainBChanges Families [] stock rooted (links Families)) == Right Nothing)
        , refused "ROOT1's hook without its stub" Families (put rooted (core1Stub, le trapFill))
        , refused "a tick hook that leads elsewhere" Families (put parent (0xd0b58, le 0xe8bd8800))
        , refused "core 0's tick entering another leaf" Families (put parent (0x40b58, le 0xe8bd8800))
        , refused "another core gate" Families (put parent (0x4b44c, le 0))
        , refused "an open persistence guard" Families (put parent (guardEntry backupGuard, le 0))
        , refused "a changed word of loader B that no earlier stage owns" Families (put parent (0xd4000, le 0))
        , refused "a used word of the bank" Families (put parent (0xb35ffc, le 1))
        , refused "a used word of the pages" Families (put parent (0xb24ffc, le 1))
        , ("domain B is owned after KD3b alone", map (isLeft . domainBOwned) [parent, after, final] == [True, True, False])
        , refused "KD3b without KD3a" Scheduler parent
        , refused "KD3b over another KD3a body" Scheduler (put after (0xb2bc04, le 0))
        , refused "KD3b twice" Scheduler final
        , ("KD4a writes its runs and its page's first word alone", [changeAddress c | c <- changesMade interrupts] == sort [0xd6000, 0xd6004, fillAt, 0xb24f00])
        , refused "KD4a without KD3b" Interrupts after
        , refused "KD4a twice" Interrupts controlled
        , ("KD4a over code of an earlier unit", isLeft (domainBChanges Interrupts [] stock final [(u, if u == InterruptControl then link {linkedRuns = (fillAt - 4, B.replicate 4 0) : linkedRuns link} else link) | (u, link) <- links Interrupts]))
        , ("KD4a over the safety stage makes the same changes", fmap changesMade (domainBChanges Interrupts safety stock safe (links Interrupts)) == Right (changesMade interrupts))
        , refusedSafety "the safety stage without its report" [] safe
        , refusedSafety "a report without the safety stage" safety final
        , refusedSafety "a changed word of the safety stage's code" safety (put safe (0xb28604, le 0))
        , refusedSafety "a hook of the safety stage taken back" safety (put safe (0xb2a0e0, le 0))
        , refusedSafety "a report without the hook in core 1's witness" (filter ((/= 0xb2a0e0) . fst . safetyRange) safety) safe
        , refusedSafety "a report that names another word" (SafetyRun (0xb2a0e4, 0xb2a0e8) (sha256Hex (sha256 (le 0))) : safety) safe
        , refusedSafety "a changed word of core 1's witness beside the hook" safety (put safe (0xb2a004, le 0))
        , ("the safety stage under KD3b", isLeft (domainBChanges Scheduler safety stock after (links Scheduler)))
        , refusedLink "a run over K1's timer" (other Cyclic (0xd4a10, B.replicate 4 0))
        , refusedLink "a run over the tick hook" (other Cyclic (0xd0b58, B.replicate 4 0))
        , refusedLink "a body past its range" (other Queues (0xb2f6ec, B.replicate 8 0))
        , refusedLink "two runs over one word" (other Cyclic (0xd5024, B.replicate 4 0))
        , refusedLink "a missing unit" (drop 1 (links Families))
        , ("a pair that builds a pointer into a replaced run is found, one that builds an offset is not"
          , (strayPair [0xe5810000], strayPair [0xe7921000]) == ([(0x620000, 0xd5024)], []))
        , ("a pointer into a replaced run is found, one to its entry is not", (stray 0x620000 0xd5024, stray 0x620000 0xd5020) == ([(0x620000, 0xd5024)], [])) ]
      bad = [name | (name, False) <- sortOn fst checks]
  mapM_ (putStrLn . ("failed: " ++)) bad
  unless (null bad) exitFailure
