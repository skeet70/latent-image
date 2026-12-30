-- | `chargerChanges` over images with the fault path in both of its forms: the tick passes the fault path, the charger and
-- then the parent's own target, and an image without the whole fault path gets no charger.
module Main (main) where

import Control.Monad (unless)
import Data.Bits (shiftR)
import qualified Data.ByteString as B
import Data.Either (isLeft)
import Data.List (isInfixOf, isSuffixOf)
import Data.Word (Word32)
import Replacement.RootTask.FlashCharger (chargerChanges, codeStart, wordsStart)
import Replacement.RootTask.NandGuards (Change (..), branchTarget, wordAt)
import Replacement.RootTask.SwitchOff (Run (..), runName, runStart, stateBlock, switchOffChanges, tickTail)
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
  images <- mapM (\(name, parent, target) -> (\image -> (name, image, target)) <$> install name parent)
    [("core 0's witness", alone, 0xb25090), ("core 1's own witness", watched, 0xb2a040)]
  let
    changed = chargerChanges linked charger
    accepted = concat
      [ case changed image of
          Left message -> [name ++ " is refused: " ++ message]
          Right (_, changes) ->
            let staged = apply changes image
                to at = branchTarget at (wordAt staged at)
            in [name ++ ": the tick does not pass the charger" | to tickTail /= Just codeStart || to (codeStart + 0x10) /= Just target]
              ++ [name ++ ": a second charger is admitted" | not (isLeft (changed staged))]
              ++ [name ++ ": a change does not name the parent's word" | any (\(Change at old _) -> wordAt image at /= old) changes]
      | (name, image, target) <- images ]
    refusals name image =
      [ (name ++ ": " ++ what, write [(at, word)] image)
      | (what, at, word) <-
          [("the tick passes by the fault path", if name == "core 0's witness" then 0xb25008 else 0x40b58, 0xe8bd8800), ("faults pass by it", 0xb25028, 0xeb000010)
          , ("one word of its checks is another", runStart Body + 0x40, 0xe1a00000), ("one word of its entries is another", runStart Entries + 0x20, 0xe1a00000)
          , ("one word of its rare checks is another", runStart Ticks + 0x10, 0xe1a00000), ("its tick ends elsewhere", tickTail, 0xe12fff1e)
          , ("the code's range is taken", codeStart + 0x5fc, 1), ("the words are taken", wordsStart + 0x1c, 1)] ]
    refused = [("no fault path", alone), ("no fault path, core 1's own witness", watched)]
      ++ concat [refusals name image | (name, image, _) <- images]
      ++ [ ("core 1's hook " ++ show n ++ " is missing", write [(at, word)] image)
         | (name, image, _) <- images, name /= "core 0's witness", (n, at, word) <- [(1 :: Int, 0xb2ac58, 0xe35200c8), (2, 0xb2a0e0, 0xe35c00c8)] ]
    failures = accepted
      ++ ["admitted: " ++ name | (name, image) <- refused, not (isLeft (changed image))]
      ++ ["the charger's words lie in the fault path's" | wordsStart + 0x20 > fst stateBlock]
      ++ ["a cut charger is admitted" | (_, image, _) <- images, not (isLeft (chargerChanges linked (B.take 0x10 charger) image))]
      ++ ["the refusal without the fault path does not name it" | either (not . ("fault path" `isInfixOf`)) (const True) (changed alone)]
  mapM_ putStrLn failures
  unless (null failures) exitFailure
