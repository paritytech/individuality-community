// Copyright (C) Parity Technologies (UK) Ltd.
// This file is part of Individuality.
// SPDX-License-Identifier: Apache-2.0

// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
// http://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.

pragma solidity ^0.8.30;

import "../../scarcity/sol/IScarcityCollection.sol";

/// @title PledgeGame
/// @notice A winner-takes-all round staked with pledges. Each player pledges a token to this
/// contract, anyone reports the pledge with `join`, and the operator settles: the winner's stake
/// is released and every other stake goes to the winner, who seizes it as delegate or claims it
/// from this contract.
/// @dev The tokens never leave their holders' keys before settlement, so the contract keeps no
/// custody until then. A round that is never settled ends when the pledges expire, and the players
/// keep their stakes. The operator settles in one of two ways:
/// - `settle` names the winner's stake key the delegate of each other stake. The winner then
///   seizes each prize fee-less into a fresh key, so it names no keys in advance.
/// - `settleIntoCustody` seizes each other stake into this contract, which holds any number, and
///   the winner takes each prize out with `claimPrize`. The winner names no keys in advance.
/// The contract does not seize into a key, because anyone can send a token to an empty key first
/// and make the whole settlement revert.
/// The contract follows the rules `IScarcityCollection` sets for contracts that take pledges:
/// - `join` counts a token only when the pledge names this contract and outlives `deadline` by
///   more than `CLAIM_WINDOW`.
/// - `join` counts a token only while it has a feeless move left, which the winner's seize spends.
/// - `join` credits `ownerOf`, never `msg.sender`, so a front-run `join` credits the holder.
/// - `settle` and `settleIntoCustody` run only before `deadline` and check that each stake still
///   has its credited holder, so every stake they act on is pledged here by the holder `join`
///   credited. A settlement reverts as a whole.
/// - After `settle`, the winner has at least `CLAIM_WINDOW` to seize. The losers keep the stakes
///   it does not seize before the pledges expire.
/// A fixture: it accepts one collection, fixed at deployment, and keeps no other record.
/// @custom:security-contact admin@parity.io
contract PledgeGame {
    /// @notice The most stakes one round holds, which bounds `settle`.
    uint256 public constant MAX_STAKES = 8;
    /// @notice The shortest time in seconds the winner has to seize the prizes after `settle`.
    uint64 public constant CLAIM_WINDOW = 5 minutes;

    /// @notice The collection whose tokens this round takes.
    IScarcityCollection public immutable collection;
    /// @notice The Unix second from which the round can no longer settle. A stake's pledge must
    /// outlive it by more than `CLAIM_WINDOW`.
    uint64 public immutable deadline;
    /// @notice The account that settles the round.
    address public immutable operator;

    /// @notice The stakes, in the order they joined.
    uint256[] public stakes;
    /// @notice The holder each stake was credited to when it joined.
    mapping(uint256 => address) public stakerOf;
    /// @notice True once the round has settled.
    bool public settled;
    /// @notice The holder credited with the winning stake of a round settled into custody.
    address public winner;

    /// @notice The token's pledge does not name this contract.
    error NotPledgedHere();
    /// @notice The token's pledge ends before the round can settle and the winner can seize.
    error PledgeTooShort();
    /// @notice The token has no feeless move left for the winner's seize.
    error NoFeelessMove();
    /// @notice The token already counts as a stake.
    error AlreadyJoined();
    /// @notice The round holds `MAX_STAKES` stakes.
    error Full();
    /// @notice The round has settled.
    error Settled();
    /// @notice Only the operator may settle.
    error NotOperator();
    /// @notice The winning token is not a stake of this round.
    error UnknownStake();
    /// @notice The round can no longer settle, because the time has reached `deadline`.
    error PastDeadline();
    /// @notice A stake no longer has the holder it was credited to.
    error StakeMoved();
    /// @notice Only the winner of a round settled into custody may claim a prize.
    error NotWinner();

    /// @param collection_ The collection whose tokens this round takes.
    /// @param deadline_ The Unix second from which the round can no longer settle.
    constructor(address collection_, uint64 deadline_) {
        collection = IScarcityCollection(collection_);
        deadline = deadline_;
        operator = msg.sender;
    }

    /// @notice Count a token pledged to this contract as a stake of its holder.
    /// @dev Anyone may call, because the pledge is the holder's consent and the credit goes to
    /// `ownerOf`. The holder cannot move a pledged token, so a feeless move that is left now is
    /// still left when the winner seizes.
    /// @param tokenId The pledged token.
    function join(uint256 tokenId) external {
        if (settled) revert Settled();
        if (stakerOf[tokenId] != address(0)) revert AlreadyJoined();
        if (stakes.length == MAX_STAKES) revert Full();
        (address pledgee, uint64 until) = collection.pledgeOf(tokenId);
        if (pledgee != address(this)) revert NotPledgedHere();
        if (until <= deadline + CLAIM_WINDOW) revert PledgeTooShort();
        (,,,, uint16 feelessMovesLeft) = collection.instanceInfo(tokenId);
        if (feelessMovesLeft == 0) revert NoFeelessMove();
        stakerOf[tokenId] = collection.ownerOf(tokenId);
        stakes.push(tokenId);
    }

    /// @notice Release the winner's stake and name the winner's stake key the delegate of every
    /// other stake.
    /// @dev The winner's key holds its own stake, so it cannot receive a prize. As delegate it
    /// seizes each prize into a fresh key with the native fee-less call, while the pledges last.
    /// Reverts for a winner that is a contract, which cannot sign that call; `settleIntoCustody`
    /// serves such a winner. `settle` makes the checks of `settleIntoCustody`, for the same
    /// reasons.
    /// @param winningToken The stake whose holder wins.
    function settle(uint256 winningToken) external {
        if (msg.sender != operator) revert NotOperator();
        if (settled) revert Settled();
        if (block.timestamp >= deadline) revert PastDeadline();
        address staker = stakerOf[winningToken];
        if (staker == address(0)) revert UnknownStake();
        settled = true;
        for (uint256 i; i < stakes.length; ++i) {
            uint256 token = stakes[i];
            if (collection.ownerOf(token) != stakerOf[token]) revert StakeMoved();
            if (token == winningToken) {
                collection.release(token);
            } else {
                collection.setDelegate(token, staker);
            }
        }
    }

    /// @notice Release the winner's stake and seize every other stake into this contract.
    /// @dev Each loser's stake moves through `seize` with this contract as the destination, so it
    /// lands in the contract's custody next to the others. Every pledge that `join` counted
    /// outlives `deadline`, so no counted pledge lapses before the settlement runs. A
    /// `forceTransfer` by the collection owner can move a stake to a new holder, who can then
    /// pledge it here again. So the settlement checks `ownerOf` against the credited holder.
    /// @param winningToken The stake whose holder wins.
    function settleIntoCustody(uint256 winningToken) external {
        if (msg.sender != operator) revert NotOperator();
        if (settled) revert Settled();
        if (block.timestamp >= deadline) revert PastDeadline();
        address staker = stakerOf[winningToken];
        if (staker == address(0)) revert UnknownStake();
        settled = true;
        winner = staker;
        for (uint256 i; i < stakes.length; ++i) {
            uint256 token = stakes[i];
            if (collection.ownerOf(token) != stakerOf[token]) revert StakeMoved();
            if (token == winningToken) {
                collection.release(token);
            } else {
                collection.seize(token, address(this));
            }
        }
    }

    /// @notice Move a prize this contract holds to `to`, as the winner of a round settled into
    /// custody.
    /// @dev The contract moves the token as its holder, through `transferFrom`.
    /// @param tokenId The prize to move.
    /// @param to The empty key or contract to move the prize to.
    function claimPrize(uint256 tokenId, address to) external {
        if (msg.sender != winner) revert NotWinner();
        collection.transferFrom(address(this), to, tokenId);
    }

    /// @notice How many stakes the round holds.
    /// @return count The number of stakes.
    function stakeCount() external view returns (uint256 count) {
        return stakes.length;
    }
}
