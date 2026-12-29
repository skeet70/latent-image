-- | `rootChanges` on a synthetic FFBOOT: the interrupt exit writes every status bit but A back and counts an interrupted
-- IT block, and each step publishes its own words.
module Main (main) where

import qualified A32
import Control.Monad (unless)
import Data.Bits (complement, shiftR, (.&.))
import qualified Data.ByteString as B
import Data.Either (isLeft)
import Data.List (sortOn)
import Data.Word (Word32)
import Replacement.RootTask.NandGuards (Change (..))
import Replacement.RootTask.RootImage
import Replacement.RootTask.WitnessPlacement (trapFill, witnessRetiredRuns)
import System.Exit (exitFailure)

image :: [(Word32, [Word32])] -> B.ByteString
image parts = B.concat (go 0 (sortOn fst parts))
  where
    size = 0x1040000
    go at [] = [B.replicate (size - at) 0]
    go at ((address, ws) : rest) =
      B.replicate (fromIntegral address - at) 0 : B.concat (map le ws) : go (fromIntegral address + 4 * length ws) rest
    le word = B.pack [fromIntegral (word `shiftR` place) | place <- [0, 8, 16, 24]]

stock :: [(Word32, [Word32])]
stock = [(low, replicate (fromIntegral (high - low) `div` 4) trapFill) | (low, high) <- witnessRetiredRuns]
  ++ [ (0x40360, [0xe169f001]), (0x437a4, [0xe8bd0ff0]), (0xef8d1c, [0xebe0b42d]), (0xef8d48, [0xeb03c5ae])
     , (0xf01bc8, [0xe92d48f0]), (0xefcb88, [0xe92d4800]), (0xefca6c, [0xe92d4ff0]) ]

symbols :: [(String, Word32)]
symbols = zip
  [ "xm1_root_create_task_bridge", "xm1_root_start_soak", "xm1_root_count_return", "xm1_root_count_resume"
  , "xm1_saclac_driver_bridge", "xm1_saclac_router_entry_bridge", "xm1_saclac_dispatch_entry_bridge" ] [0xb39000, 0xb39010 ..]

changesOf :: Step -> ExitForm -> [(Word32, [Word32])] -> Either String [Change]
changesOf step form parts = snd <$> rootChanges step form (\name -> maybe (Left name) Right (lookup name symbols)) (image parts)

-- | From 0x40360 with r1 the saved status: the status written and the address the exit continues at.
exit :: [Change] -> Word32 -> Maybe (Word32, Word32)
exit changes = go (8 :: Int) 0x40360 Nothing False
  where
    go 0 _ _ _ _ = Nothing
    go steps pc written zero status = case lookup pc [(changeAddress change, changeNew change) | change <- changes] of
      Nothing -> (\word -> (word, pc)) <$> written
      Just word -> case A32.decode pc word of
        A32.Branch (A32.Cond condition) False target | condition == 14 || (condition == 0 && zero) -> go (steps - 1) target written zero status
        A32.Branch (A32.Cond 0) False _ -> go (steps - 1) (pc + 4) written zero status
        A32.DataProcessing (A32.Cond 14) A32.BIC False (A32.Reg 1) (A32.Reg 1) (A32.Immediate bits) -> go (steps - 1) (pc + 4) written zero (status .&. complement bits)
        A32.DataProcessing (A32.Cond 14) A32.TST _ _ (A32.Reg 1) (A32.Immediate bits) -> go (steps - 1) (pc + 4) written (status .&. bits == 0) status
        _ | word == 0xe16ff001 -> go (steps - 1) (pc + 4) (Just status) zero status
        _ -> Nothing

main :: IO ()
main = do
  let sites step form = map changeAddress <$> changesOf step form stock
      entries = [0xefca6c, 0xefcb88, 0xf01bc8]
      without address = [part | part@(at, _) <- stock, at /= address]
      -- Thumb with IRQ enabled, GE set and A set by the entry; then the same inside the first and the last IT slot.
      plain = 0x600f0133
      results = either (const []) (\changes -> map (exit changes) [plain, plain + 0x06001000, plain + 0x00000800]) (changesOf Soak RestoringExit stock)
      failures =
        [ "the exit writes and continues at " ++ show results
        | results /= [Just (0x600f0033, 0x40364), Just (0x660f1033, 0xb39020), Just (0x600f0833, 0xb39020)] ]
        ++ ["the soak publishes an entry of Task 43" | either (const True) (any (`elem` entries)) (sites Soak RestoringExit)]
        ++ ["the owned step lacks an entry of Task 43" | either (const True) (\at -> not (all (`elem` at) entries)) (sites Owned RestoringExit)]
        ++ ["the control changes the interrupt exit" | either (const True) (elem 0x40360) (sites Soak StockExit)]
        ++ ["a site without its stock word was admitted" | not (isLeft (changesOf Soak RestoringExit (without 0xef8d48)))]
        ++ ["a stub over words that are not the trap fill was admitted" | not (isLeft (changesOf Soak RestoringExit (without 0x4b41c)))]
  mapM_ putStrLn failures
  unless (null failures) exitFailure
  putStrLn "root image words: ok"
