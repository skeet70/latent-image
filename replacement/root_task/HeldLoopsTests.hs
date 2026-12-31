-- | `heldLoopChanges` on a synthetic FFBOOT: running each loop's changed word reaches the owned panic whose unit and line
-- the witness decoder names as that loop.
module Main (main) where

import qualified A32
import Control.Monad (unless)
import Data.Bits (shiftR, (.&.))
import qualified Data.ByteString as B
import Data.Either (isLeft)
import Data.List (sortOn)
import Data.Word (Word32)
import Replacement.RootTask.HeldLoops (heldLoopChanges, publishedTable)
import Replacement.RootTask.NandGuards (Change (..))
import Replacement.RootTask.WitnessPlacement (trapFill, witnessRetiredRuns)
import Replacement.Witness.HeldLoops
import System.Exit (exitFailure)

-- | A zero image with words written at their addresses.
image :: [(Word32, [Word32])] -> B.ByteString
image parts = B.concat (go 0 (sortOn fst parts))
  where
    size = 0x1040000
    go at [] = [B.replicate (size - at) 0]
    go at ((address, ws) : rest) =
      B.replicate (fromIntegral address - at) 0 : B.concat (map le ws) : go (fromIntegral address + 4 * length ws) rest
    le word = B.pack [fromIntegral (word `shiftR` place) | place <- [0, 8, 16, 24]]

parts' :: [(Word32, [Word32])]
parts' = [(low, replicate (fromIntegral (high - low) `div` 4) trapFill) | (low, high) <- witnessRetiredRuns]
  ++ [(loop, [0xeafffffe]) | loop <- allLoops]

allLoops :: [Word32]
allLoops = concatMap heldLoops [minBound .. maxBound]

-- | Follows branches and immediate moves from an address to an `svc`: its immediate, r0 and r1.
run :: [Change] -> Word32 -> Maybe (Word32, Word32, Word32)
run changes = go (16 :: Int) 0 0
  where
    go 0 _ _ _ = Nothing
    go steps r0 r1 pc = do
      word <- lookup pc [(changeAddress change, changeNew change) | change <- changes]
      case A32.decode pc word of
        A32.Branch (A32.Cond 14) False target -> go (steps - 1) r0 r1 target
        A32.DataProcessing (A32.Cond 14) A32.MOV False (A32.Reg 0) _ (A32.Immediate value) -> go (steps - 1) value r1 (pc + 4)
        A32.DataProcessing (A32.Cond 14) A32.MOV False (A32.Reg 1) _ (A32.Immediate value) -> go (steps - 1) r0 value (pc + 4)
        A32.Rejected A32.SupervisorCall -> Just (word .&. 0xffffff, r0, r1)
        _ -> Nothing

main :: IO ()
main = do
  let boot = image parts'
      without address = [part | part@(at, _) <- parts', at /= address]
      failures = case heldLoopChanges boot of
        Left message -> ["the stock loops were refused: " ++ message]
        Right (_, changes) ->
          [ "loop " ++ show loop ++ " runs to " ++ show reached
          | loop <- allLoops, let reached = run changes loop
          , maybe True (\(immediate, unit, line) -> immediate /= 0x57544e || heldLoopAt unit line /= Just loop) reached ]
        ++ ["a site that is not a loop was admitted" | not (isLeft (heldLoopChanges (image (without 0x6df054))))]
        ++ ["code over words that are not the trap fill was admitted" | not (isLeft (heldLoopChanges (image (without 0x4b41c))))]
        ++ ["stock's loops have a table" | publishedTable boot /= Right Nothing]
        ++ ["the changed image does not have the table" | fmap (publishedTable . changed) made /= Right (Right (Just heldLoopTable))]
        ++ ["an image with another line at a loop was admitted" | not (either (const False) (isLeft . publishedTable . changed . map renumbered) made)]
      made = snd <$> heldLoopChanges boot
      changed changes = foldl (\bytes c -> let at = fromIntegral (changeAddress c) in B.concat [B.take at bytes, word32 (changeNew c), B.drop (at + 4) bytes]) boot changes
      renumbered c = if changeNew c == 0xe3a01002 then c {changeNew = 0xe3a01003} else c
      word32 word = B.pack [fromIntegral (word `shiftR` place) | place <- [0, 8, 16, 24]]
  mapM_ putStrLn failures
  unless (null failures) exitFailure
  putStrLn ("held loops: " ++ show (length allLoops) ++ " loops")
