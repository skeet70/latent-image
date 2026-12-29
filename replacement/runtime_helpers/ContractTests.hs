module Main (main) where

import Control.Monad (unless)
import qualified Data.ByteString as B
import Data.Either (isLeft, isRight)
import Replacement.RuntimeHelpers.Contract
import System.Environment (getArgs)
import System.Exit (exitFailure)

main :: IO ()
main = do
  arguments <- getArgs
  contract <- B.readFile (concat (take 1 arguments))
  helpers <- either fail pure (parseContract contract)
  let quiet = B.replicate 0x89d000 0
      placed at word = either error id (overlay 0 quiet [(at, B.pack [fromIntegral (word `div` 256 ^ index) | index <- [0 .. 3 :: Int]])])
      found at word = map branchTarget (interiorBranches helpers (placed at (word :: Integer)))
      image4 = B.pack (take 2631680 (cycle [0 .. 250]))
      parent = B.replicate (fromIntegral image4Base) 0 <> image4 <> B.replicate 64 0
      linked = [B.replicate (extentBytes (runExtent run)) 0xe7 | run <- runs]
      flipped at bytes = let (before, rest) = B.splitAt at bytes in before <> B.map (+ 1) (B.take 1 rest) <> B.drop 1 rest
      lastByte = fromIntegral (extentEnd (runExtent (last runs))) - 1
      beside = fromIntegral (extentEnd (runExtent (last runs)))
      written = replaceRuns image4 parent linked >>= overlay 0 parent . map (\(at, _, new) -> (at, new))
      checks =
        [ ("the checked-in contract is admitted", isRight (parseContract contract))
        , ("a parent with stock runs takes the linked bytes", fmap (B.index `flip` lastByte) written == Right 0xe7)
        , ("the byte after a run stays", fmap (B.index `flip` beside) written == Right (B.index parent beside))
        , ("a parent changed inside a run is refused", isLeft (replaceRuns image4 (flipped lastByte parent) linked))
        , ("a parent changed beside a run is taken", isRight (replaceRuns image4 (flipped beside parent) linked))
        , ("a short run is refused", isLeft (replaceRuns image4 parent (map (B.drop 4) linked)))
        , ("a missing run is refused", isLeft (replaceRuns image4 parent (drop 1 linked)))
        , ("a call of an entry is no interior branch", null (found 0x722ff8 0xebfffc15))
        , ("a call past an entry is found", found 0x722ff8 0xebfffc16 == [0x722058])
        , ("a conditional forward branch into a body is found", found 0x721000 0x0a0002c0 == [0x721b08])
        , ("a state-changing call of an entry is found", found 0x722ff8 0xfafffc15 == [0x722054])
        , ("a branch inside a run is not reported", null (found 0x722054 0xea000001))
        ]
      failed = [name | (name, False) <- checks]
  mapM_ putStrLn failed
  unless (null failed) exitFailure
