-- | `chargerChanges` over images with the fault path: with core 1's own witness the tick passes the fault path, the charger
-- and then core 1's watch. An image without the whole fault path or without core 1's part gets no charger.
module Main (main) where

import Control.Monad (unless)
import Data.Bits (shiftR)
import qualified Data.ByteString as B
import Data.Either (isLeft)
import Data.List (isSuffixOf)
import Data.Word (Word32)
import Replacement.RootTask.FlashCharger (chargerChanges, codeStart, wordsStart)
import Replacement.RootTask.NandGuards (Change (..), branchTarget, wordAt)
import Replacement.RootTask.SwitchOff (Run (..), runName, runStart, stateBlocks, switchOffChanges, tickTail)
import System.Environment (getArgs)
import System.Exit (die, exitFailure)

le :: Word32 -> B.ByteString
le word = B.pack [fromIntegral (word `shiftR` place) | place <- [0, 8, 16, 24]]

write :: [(Word32, Word32)] -> B.ByteString -> B.ByteString
write changes boot = foldr one boot changes
  where one (at, word) image = B.concat [B.take (fromIntegral at) image, le word, B.drop (fromIntegral at + 4) image]

apply :: [Change] -> B.ByteString -> B.ByteString
apply changes = write [(at, new) | Change at _ new <- changes]

-- | A parent of the fault path whose core 0 witness has its calls, and one whose core 1 has its own witness as well.
alone, watched :: B.ByteString
alone = write [(0xd0cf4, 0xeafffffe), (0xb25028, 0xeb000010), (0xb25008, 0x0b000020)] (B.replicate 0x1040000 0)
watched = write ([(0xd0cf4, branch 0xd0cf4 0xb2a00c), (0x40b58, branch 0x40b58 0xb2a040), (0xb2ac58, 0xe35200c8), (0xb2a0e0, 0xe35c00c8)]
  ++ [(at, 0xe7f0def0) | at <- [0xb35800, 0xb35804 .. 0xb35bfc]]) alone
  where branch at to = 0xea000000 + ((to - at - 8) `shiftR` 2) `mod` 0x1000000

entries :: String
entries = "-entries.bin"

main :: IO ()
main = do
  paths <- getArgs
  (chargerPath, prefix) <- case (paths, [take (length path - length entries) path | path <- paths, entries `isSuffixOf` path]) of
    (charger : _, [prefix]) -> pure (charger, prefix)
    _ -> die "usage: flash-charger-tests CHARGER_BIN WITNESS_OFF_BIN ..."
  charger <- B.readFile chargerPath
  runs <- mapM (\run -> (,) run <$> B.readFile (prefix ++ "-" ++ runName run ++ ".bin")) [minBound .. maxBound :: Run]
  let linked run = maybe B.empty id (lookup run runs)
      install name parent = either (\message -> die (name ++ ": " ++ message)) (\(_, changes) -> pure (apply changes parent)) (switchOffChanges linked parent)
  onlyCore0 <- install "core 0's witness" alone
  image <- install "core 1's own witness" watched
  -- The word the path's stage changes over the idle stage: core 1's wait goes on in that stage.
  overIdle <- case [runStart Core1 + at | at <- [0, 4 .. fromIntegral (B.length (linked Core1)) - 4], wordAt (linked Core1) at == 0xe35c00c8] of
    [at] -> pure (\to -> write [(at, 0xea000000 + ((to - at - 8) `shiftR` 2) `mod` 0x1000000)] image)
    _ -> die "core 1's wait entry has not one last compare"
  let
    changed = chargerChanges linked charger
    withIdle = write [(0xb359c8, 0xe35c00c7)] -- `IdlePark.bankShift`
    accepted = case changed image of
      Left message -> ["refused: " ++ message]
      Right (_, changes) ->
        let staged = apply changes image
            to at = branchTarget at (wordAt staged at)
        in ["the tick does not pass the charger" | to tickTail /= Just codeStart || to (codeStart + 0x10) /= Just 0xb2a040]
          ++ ["a second charger is admitted" | not (isLeft (changed staged))]
          ++ ["a change does not name the parent's word" | any (\(Change at old _) -> wordAt image at /= old) changes]
    refused = [("no fault path", alone), ("no fault path, core 1's own witness", watched), ("the fault path without core 1's part", onlyCore0)]
      ++ [ (what, write [(at, word)] image)
         | (what, at, word) <-
             [ ("the tick passes by the fault path", 0x40b58, 0xe8bd8800), ("faults pass by it", 0xb25028, 0xeb000010)
             , ("core 1 has no witness", 0xd0cf4, 0xeafffffe), ("core 1's leaf has no hook", 0xb2ac58, 0xe35200c8), ("the wait has no hook", 0xb2a0e0, 0xe35c00c8)
             , ("one word of its checks is another", runStart Body + 0x40, 0xe1a00000), ("one word of its entries is another", runStart Entries + 0x20, 0xe1a00000)
             , ("one word of its rare checks is another", runStart Ticks + 0x10, 0xe1a00000), ("one word of core 1's hooks is another", runStart Core1 + 0x10, 0xe1a00000)
             , ("its tick ends elsewhere", tickTail, 0xe12fff1e), ("the code's range is taken", codeStart + 0x67c, 1), ("the words are taken", wordsStart + 0x1c, 1) ] ]
    failures = accepted
      ++ ["refused over the idle stage" | isLeft (changed (withIdle (overIdle 0xb35a80)))]
      ++ ["admitted: core 1's wait goes on in an idle stage that is not there" | not (isLeft (changed (overIdle 0xb35a80)))]
      ++ ["admitted: core 1's wait goes on elsewhere" | not (isLeft (changed (withIdle (overIdle 0xb35a84))))]
      ++ ["admitted: " ++ name | (name, other) <- refused, not (isLeft (changed other))]
      ++ ["the charger's words lie in the fault path's" | any ((< wordsStart + 0x20) . fst) stateBlocks]
      ++ ["a cut charger is admitted" | not (isLeft (chargerChanges linked (B.take 0x10 charger) image))]
  mapM_ putStrLn failures
  unless (null failures) exitFailure
