module Main (main) where

import Control.Monad (unless)
import qualified Data.ByteString as B
import Data.Either (isLeft, isRight)
import Replacement.RuntimeHelpers.Contract
import System.Environment (getArgs)
import System.Exit (exitFailure)

main :: IO ()
main = do
  contracts <- getArgs >>= mapM B.readFile
  let failed = concat (zipWith checked [minBound .. maxBound] contracts) ++ concatMap branches (take 1 contracts)
  mapM_ putStrLn failed
  unless (length contracts == length [minBound .. maxBound :: Image] && null failed) exitFailure

-- | Which words 'interiorBranches' reports, over image 4's contract.
branches :: B.ByteString -> [String]
branches bytes = case parseContract Image4 bytes of
  Left problem -> [problem]
  Right contract ->
    let quiet = B.replicate 0x89d000 0
        placed at word = either error id (overlay 0 quiet [(at, B.pack [fromIntegral (word `div` 256 ^ index) | index <- [0 .. 3 :: Int]])])
        found at word = map branchTarget (interiorBranches Image4 contract (placed at (word :: Integer)))
     in [ name
        | (name, False) <-
            [ ("a call of an entry is no interior branch", null (found 0x722ff8 0xebfffc15))
            , ("a call past an entry is found", found 0x722ff8 0xebfffc16 == [0x722058])
            , ("a conditional forward branch into a body is found", found 0x721000 0x0a0002c0 == [0x721b08])
            , ("a state-changing call of an entry is found", found 0x722ff8 0xfafffc15 == [0x722054])
            , ("a branch inside a run is not reported", null (found 0x722054 0xea000001))
            ]
        ]

checked :: Image -> B.ByteString -> [String]
checked image contract = [imageName image ++ ": " ++ name | (name, False) <- checks]
  where
    base = fromIntegral (imageBase image)
    stock = B.pack (take (lastByte + 0x80 - base) (cycle [0 .. 250]))
    parent = B.replicate base 0 <> stock
    linked = [B.replicate (extentBytes (runExtent run)) 0xe7 | run <- runs image]
    flipped at bytes = let (before, rest) = B.splitAt at bytes in before <> B.map (+ 1) (B.take 1 rest) <> B.drop 1 rest
    lastByte = fromIntegral (extentEnd (runExtent (last (runs image)))) - 1
    beside = lastByte + 1
    written = replaceRuns image stock parent linked >>= overlay 0 parent . map (\(at, _, new) -> (at, new))
    checks =
      [ ("the checked-in contract is admitted", isRight (parseContract image contract))
      , ("a parent with stock runs takes the linked bytes", fmap (B.index `flip` lastByte) written == Right 0xe7)
      , ("the byte after a run stays", fmap (B.index `flip` beside) written == Right (B.index parent beside))
      , ("a parent changed inside any run is refused", all (\run -> isLeft (replaceRuns image stock (flipped (fromIntegral (extentStart (runExtent run))) parent) linked)) (runs image))
      , ("a parent changed beside a run is taken", isRight (replaceRuns image stock (flipped beside parent) linked))
      , ("a short run is refused", isLeft (replaceRuns image stock parent (map (B.drop 4) linked)))
      , ("a missing run is refused", isLeft (replaceRuns image stock parent (drop 1 linked)))
      ]
