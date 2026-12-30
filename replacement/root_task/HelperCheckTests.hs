-- | `checkRows` on a synthetic guarded FFBOOT: what it writes, and the parents it refuses.
module Main (main) where

import Control.Monad (unless)
import Data.Bits (shiftR)
import qualified Data.ByteString as B
import Data.Either (isLeft)
import Data.List (sortOn)
import Data.Word (Word32)
import Replacement.RootTask.HelperCheck
import Replacement.RootTask.NandGuards (Change (..), Guard (..), backupGuard, jump, nandGuards, wordAt)
import Replacement.RootTask.RootImage (core1Leaving, core1Stub)
import Replacement.RootTask.WitnessPlacement (coreGateWords, trapFill, witnessRetiredRuns)
import System.Exit (exitFailure)

le :: Word32 -> B.ByteString
le word = B.pack [fromIntegral (word `shiftR` place) | place <- [0, 8, 16, 24]]

image :: [(Word32, B.ByteString)] -> B.ByteString
image parts = B.concat (go 0 (sortOn fst parts))
  where
    size = 0x1040000
    go at [] = [B.replicate (size - at) 0]
    go at ((address, bytes) : rest) = B.replicate (fromIntegral address - at) 0 : bytes : go (fromIntegral address + B.length bytes) rest

parts' :: [(Word32, B.ByteString)]
parts' =
  [(guardEntry g, le (known (jump (guardEntry g) (guardRefuser g)))) | g <- backupGuard : nandGuards]
    ++ [(0xaefb80, le 0xaf0e40), (0xaef7ac, le (known (jump 0xaef7ac 0xaf0f20)))]
    ++ [(0x40b58, le (known (jump 0x40b58 0xb25000))), (0x71fe7c, le (known (jump 0x71fe7c 0xae0000))), (0x69cbf0, le 0xe52db004)]
    ++ [(low, B.concat (replicate (fromIntegral (high - low) `div` 4) (le trapFill))) | (low, high) <- witnessRetiredRuns, low /= 0x4b41c]
    ++ [(0x4b41c, B.concat (replicate 11 (le trapFill))), (0x4b448, B.concat (map le (known (coreGateWords 0x4b448 0xb2501c))))]
    ++ [(0x4b500, B.concat (replicate ((0x4bd4c - 0x4b500) `div` 4) (le trapFill)))]
    ++ [(0xb25000, B.replicate 0x1000 0x11), (0xb29800, B.replicate 0x300 0x22)]
  where
    known = either error id

main :: IO ()
main = do
  let runs = [B.replicate (fromIntegral (min 0x40 (runSpace run))) (fromIntegral (fromEnum run + 1)) | run <- [minBound .. maxBound]]
      parent = image parts'
      without at = image [part | part@(address, _) <- parts', address /= at]
      with part = image (part : parts')
      written = checkRows parent runs
      after = either (const parent) (foldl place parent . snd) written
      place :: B.ByteString -> (Word32, B.ByteString, B.ByteString) -> B.ByteString
      place bytes (at, old, new)
        | B.take (B.length old) (B.drop (fromIntegral at) bytes) == old && B.length old == B.length new =
            B.take (fromIntegral at) bytes <> new <> B.drop (fromIntegral at + B.length new) bytes
        | otherwise = B.empty
      held address count = B.take count (B.drop (fromIntegral (address :: Word32)) after)
      refused name boot = (name, isLeft (checkRows boot runs))
      waits = B.replicate 0x20 0x33
      checked = place (place after (0xb28000, B.replicate 0x20 0, waits)) (0xd0b58, le 0, le stepHook)
      stepHook = known (jump 0xd0b58 0x4b500)
      stub = known (core1Leaving 0x4b500)
      rootHook = known (jump 0xd0b58 core1Stub)
      withStub words' boot = place boot (core1Stub, B.concat (map (const (le trapFill)) words'), B.concat (map le words'))
      hooked to boot = place boot (0xd0b58, le stepHook, le to)
      rooted = hooked rootHook (withStub stub checked)
      update boot = witnessUpdate boot held' (replaced 0xb25000 shorter)
      known = either error id
      held' = runs ++ [if start == 0xb28000 then waits else B.take (fromIntegral space) (B.drop (fromIntegral start) checked) | (_, start, space) <- spinRuns]
      replaced at run = [if start == at then run else was | ((start, _), was) <- zip witnessSpaces held']
      shorter = B.replicate 0x10 0x44
      updated = foldl (\bytes (Change at old new) -> place bytes (at, le old, le new)) checked <$> witnessUpdate checked held' (replaced 0xb25000 shorter)
      checks =
        [ ("each run is in its place", and [B.isPrefixOf bytes (held (runAddress run) (B.length bytes)) | (run, bytes) <- zip [minBound .. maxBound] runs])
        , ("nothing of the parent's witness is left behind the shorter runs", B.all (== 0) (held 0xb25040 0xfc0) && B.all (== 0) (held 0xb29840 0x3c0))
        , ("the occupied spans are the two retired runs", fmap (sortOn fst . fst) written == Right [(0x49f30, 0x49f70), (0x4a570, 0x4a5b0)])
        , refused "a parent with an open NAND entry" (without (guardEntry (last nandGuards)))
        , refused "a parent with an open backup writer" (without (guardEntry backupGuard))
        , refused "a parent without the refusal words" (without 0xaef7ac)
        , refused "a parent without the witness's tick hook" (without 0x40b58)
        , refused "a parent without the core gate" (without 0x4b448)
        , refused "a parent whose media entry goes elsewhere" (without 0x71fe7c)
        , refused "a parent with another idle task" (without 0x69cbf0)
        , refused "code where core 1's rows go" (without 0x49f30)
        , refused "bytes where the check goes" (with (0xb29000, B.singleton 1))
        , refused "bytes in core 0's result block" (with (0xb206d3, B.singleton 1))
        , refused "bytes in core 1's result block" (with (0xa5b0f0, B.singleton 1))
        , ("a run past its space", isLeft (checkRows parent (B.replicate 0x1004 1 : drop 1 runs)))
        , ("an update puts the new run in place, zeros after it, and nothing else", updated == Right (place checked (0xb25000, B.replicate 0x40 1, shorter <> B.replicate 0x30 0)))
        , ("an update to the same link changes nothing", (null <$> witnessUpdate checked held' held') == Right True)
        , ("an update refuses an image with another witness", isLeft (witnessUpdate (place checked (0xb25004, le 0x01010101, le 0)) held' (replaced 0xb25000 shorter)))
        , ("an update refuses bytes after the old run", isLeft (witnessUpdate (place checked (0xb25040, le 0, le 1)) held' (replaced 0xb25000 shorter)))
        , ("an update refuses a changed run outside the banks", isLeft (witnessUpdate checked held' (replaced 0x4a570 shorter)))
        , ("an update refuses a changed step gate", isLeft (witnessUpdate checked held' (replaced 0x4b500 (B.replicate 0x18 0x55))))
        , ("an update refuses an empty run", isLeft (witnessUpdate checked held' (replaced 0xb28800 B.empty)))
        , ("an update refuses an image whose tick goes elsewhere", isLeft (witnessUpdate (place checked (0x40b58, le (wordAt checked 0x40b58), le 0)) held' (replaced 0xb25000 shorter)))
        , ("an update refuses an image whose fault dispatch goes elsewhere", isLeft (witnessUpdate (place checked (0x4b448, le (wordAt checked 0x4b448), le 0)) held' (replaced 0xb25000 shorter)))
        , ("an update takes the same words over ROOT1's tick stub", update rooted == update checked && tickHook rooted held' == Right ThroughRoot && tickHook checked held' == Right ToWitness)
        , ("an update refuses ROOT1's hook without its stub", isLeft (update (hooked rootHook checked)))
        , ("an update refuses ROOT1's stub without its hook", isLeft (update (withStub stub checked)))
        , ("an update refuses a stub with one word changed", isLeft (update (hooked rootHook (withStub (0xe1a00000 : drop 1 stub) checked))))
        , ("an update refuses a stub that goes on elsewhere", isLeft (update (hooked rootHook (withStub (known (core1Leaving 0x4b504)) checked))))
        , ("an update refuses any other tick hook", isLeft (update (hooked (known (jump 0xd0b58 0x4b504)) checked)))
        , ("a panic's unit is read across the words after it", panicUnits (panic 0x1f) == [(0x700000, Just 0x1f)])
        , ("a five-bit unit passes over an older bank", checkPanicUnits (panic 0x1f) == Right [])
        , ("a six-bit unit is refused over an older bank", isLeft (checkPanicUnits (panic 0x20)))
        , ("a six-bit unit passes over a bank that sends it", checkPanicUnits (place (panic 0x3f) (0xb25ffc, le 0, le 6)) == Right [])
        , ("an image with other data there takes five-bit units", checkPanicUnits (place (panic 0x1f) (0xb25ffc, le 0, le 0xe1a00000)) == Right [])
        , ("and no six-bit unit", isLeft (checkPanicUnits (place (panic 0x20) (0xb25ffc, le 0, le 0xe1a00000))))
        , ("a seven-bit unit is refused there", isLeft (checkPanicUnits (place (panic 0x40) (0xb25ffc, le 0, le 6))))
        , ("a panic without a unit is named", checkPanicUnits (image [(0x700004, le 0xef57544e)]) == Right [0x700004])
        , ("a unit of the function before a shared halt is not taken for the halt's",
            checkPanicUnits (image [(0x700000, B.concat (map le [0xe3a00020, 0xe12fff1e, 0xe51ff004, 0xef57544e]))]) == Right [0x70000c])
        , ("an update refuses a run past its space", isLeft (witnessUpdate checked held' (replaced 0xb28000 (B.replicate 0x804 1)))) ]
      -- `mov r0, #unit`, `mov r1, #7`, the panic's `svc`.
      panic unit = image [(0x6ffff8, B.concat (map le [0xe3a00000 + unit, 0xe3a01007, 0xef57544e]))]
      failures = [name | (name, False) <- checks]
  mapM_ (putStrLn . ("FAIL " ++)) failures
  unless (null failures) exitFailure
  putStrLn ("helper check placement: " ++ show (length checks) ++ " cases")
